//! Host-side Slack channel core: control-plane lease fencing, 24h dual deduplication, durable
//! outbox ledger, `linked`-default identity guard, write-only secret handling, and connection
//! lifecycle hooks.

pub mod auth;
pub mod chunk;
pub mod config_store;
pub mod conversations;
pub mod dedup;
#[cfg(test)]
mod full_access_tests;
pub mod lease;
mod manager_connections;
mod manager_inbound;
mod manager_outbox;
mod manager_tools;
mod manager_views;
pub mod outbox;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_support;
#[cfg(test)]
mod tool_opt_ins_tests;
pub mod tools;
mod tools_exec;
#[cfg(test)]
mod tools_tests;

use goat2_host_kit::sqlite_journal::Journal;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    BotId, InputSource, ReplyAddress, RuntimeMode, SlackAuthMode, SlackBotBinding,
    SlackChannelScope, SlackConnectionConfig, SlackConnectionStatus, SlackDeliveryError,
    SlackLeaseState, SlackOutboxEntry, default_unlinked_runtime_mode_ceiling,
};
use regex::Regex;

use crate::secrets::store::{FileSecretStore, SecretStore, StoreError};

use self::auth::{
    IssuedLinkCode, LinkedSlackUser, RedeemLinkOutcome, SlackAuthDecision, SlackAuthDenyReason,
    SlackAuthGuard, SlackAuthRequest, SlackAuthStoreError, SlackBotBindingError,
    canonicalize_slack_bot_bindings, canonicalize_slack_channel_ids,
    conflicting_slack_binding_channels, validate_bot_bindings,
};
use self::config_store::{PersistedSlackConnection, SlackConfigStore, SlackConfigStoreError};
use self::dedup::{DedupMatchKind, SlackDedupError, SlackDedupStore};
use self::lease::{LeaseError, SlackLeaseBackend, SlackLeaseCoordinator};
use self::outbox::{OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxError, SlackOutboxLedger};

pub use self::chunk::{SLACK_CHUNK_UTF16_UNITS, chunk_slack_text};
pub use self::manager_tools::SLACK_OWNER_ACCOUNT_ID;
pub use self::manager_views::{
    map_slack_status, slack_to_unified_config, to_slack_auth_mode, to_slack_bindings,
    to_slack_scope,
};

pub(super) const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
pub(super) const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
pub(super) const SQLITE_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
pub(super) const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
pub(super) const SLACK_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
/// Minimum interval between automatic periodic pruning sweeps triggered by lease heartbeats or
/// outbox flushes (15 minutes).
pub const SLACK_PERIODIC_PRUNE_INTERVAL_MS: u64 = 15 * 60 * 1000;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;

fn configure_auto_vacuum(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(());
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(());
    }
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    if db_bytes <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        let _ = conn.execute_batch("VACUUM;");
    }
    Ok(())
}

pub(super) fn configure_sqlite_connection(
    conn: &rusqlite::Connection,
    wal: bool,
) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
    let journal = wal.then(|| Journal::prepare(conn, "slack")).transpose()?;
    configure_auto_vacuum(conn)?;
    if let Some(journal) = journal {
        journal.apply(conn, "NORMAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        conn.pragma_update(None, "journal_size_limit", SQLITE_JOURNAL_SIZE_LIMIT_BYTES)?;
    }
    Ok(())
}

pub(super) fn maintain_sqlite(conn: &rusqlite::Connection, vacuum_pages: u32, truncate: bool) {
    // PRAGMA incremental_vacuum(N) yields one row per freed page; step through all rows so
    // up to N pages are reclaimed rather than stopping after 1 page.
    if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
    }
}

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

/// Configuration request for creating or updating a Slack connection.
/// Tokens for one Socket Mode bridge start. [std::fmt::Debug] never prints them.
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
    /// Keys the host records with [SlackChannelManager::commit_admitted] once the input is on disk.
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

/// Delivery callback outcome passed to [`SlackChannelManager::flush_outbox`].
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

/// Non-secret readiness check report returned by [`SlackChannelManager::test_ping`].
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
}

impl From<StoreError> for SlackManagerError {
    fn from(err: StoreError) -> Self {
        Self::SecretStore(err.kind())
    }
}

#[derive(Debug, Clone)]
struct StoredSlackConnection {
    connection_id: String,
    enabled: bool,
    team_id: Option<String>,
    team_name: Option<String>,
    bot_user_id: Option<String>,
    auth_mode: SlackAuthMode,
    unlinked_runtime_mode_ceiling: RuntimeMode,
    channel_scope: SlackChannelScope,
    allowed_channel_ids: Vec<String>,
    bot_bindings: Vec<SlackBotBinding>,
    status: SlackConnectionStatus,
    last_error: Option<String>,
    last_delivery_error: Option<SlackDeliveryError>,
    tool_opt_ins: goat2_contracts::SlackToolOptIns,
    /// A user token is saved (kept here so the tool gate never reads the secret store).
    has_user_token: bool,
}

impl StoredSlackConnection {
    fn check_team(&self, expected: &str) -> Result<(), SlackManagerError> {
        if expected.trim().is_empty() || self.team_id.as_deref() != Some(expected) {
            return Err(SlackManagerError::WorkspaceMismatch {
                expected: expected.to_owned(),
                actual: self.team_id.clone().unwrap_or_default(),
            });
        }
        Ok(())
    }

    fn from_persisted(record: PersistedSlackConnection) -> Self {
        let status = if record.enabled {
            SlackConnectionStatus::Reconnecting
        } else {
            SlackConnectionStatus::Disabled
        };
        Self {
            connection_id: record.connection_id,
            enabled: record.enabled,
            team_id: record.team_id,
            team_name: record.team_name,
            bot_user_id: record.bot_user_id,
            auth_mode: record.auth_mode,
            unlinked_runtime_mode_ceiling: record.unlinked_runtime_mode_ceiling,
            channel_scope: record.channel_scope,
            allowed_channel_ids: record.allowed_channel_ids,
            bot_bindings: record.bot_bindings,
            status,
            last_error: record.last_error,
            last_delivery_error: record.last_delivery_error,
            tool_opt_ins: record.tool_opt_ins,
            has_user_token: false,
        }
    }

    fn to_persisted(&self) -> PersistedSlackConnection {
        PersistedSlackConnection {
            connection_id: self.connection_id.clone(),
            enabled: self.enabled,
            team_id: self.team_id.clone(),
            team_name: self.team_name.clone(),
            bot_user_id: self.bot_user_id.clone(),
            auth_mode: self.auth_mode,
            unlinked_runtime_mode_ceiling: self.unlinked_runtime_mode_ceiling.clone(),
            channel_scope: self.channel_scope,
            allowed_channel_ids: self.allowed_channel_ids.clone(),
            bot_bindings: self.bot_bindings.clone(),
            last_error: self.last_error.clone(),
            last_delivery_error: self.last_delivery_error.clone(),
            tool_opt_ins: self.tool_opt_ins.clone(),
        }
    }
}

/// Counts of rows removed during one [`SlackChannelManager::prune_and_maintain`] pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlackMaintenanceReport {
    pub dedup_pruned: usize,
    pub link_codes_pruned: usize,
    pub outbox_pruned: usize,
}

/// Coordinates Slack connections, write-only secrets, control leases, 24h multi-key dedup, durable
/// outbox replies, and `linked`-default identity authorization.
const SLACK_NAME_CACHE_LIMIT: usize = 1024;

/// Names other reads already loaded. Its lock only ever covers one map lookup or insert, never I/O
/// and never another lock, so a message that asks for a name does not wait for anything.
#[derive(Default)]
struct SlackNameCache {
    teams: BTreeMap<(String, String), String>,
    channels: BTreeMap<(String, String), String>,
    users: BTreeMap<(String, String), String>,
}

impl SlackNameCache {
    fn insert_bounded(
        map: &mut BTreeMap<(String, String), String>,
        key: (String, String),
        val: &str,
    ) {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return;
        }
        if !map.contains_key(&key)
            && map.len() >= SLACK_NAME_CACHE_LIMIT
            && let Some(first) = map.keys().next().cloned()
        {
            map.remove(&first);
        }
        map.insert(key, trimmed.to_owned());
    }
}

pub struct SlackChannelManager {
    secret_store: Arc<dyn SecretStore>,
    leases: Arc<SlackLeaseCoordinator>,
    dedup: Arc<SlackDedupStore>,
    outbox: Arc<SlackOutboxLedger>,
    auth: Arc<SlackAuthGuard>,
    config_store: Option<Arc<SlackConfigStore>>,
    token_verifier: Option<Arc<dyn SlackTokenVerifier>>,
    connections: Mutex<BTreeMap<String, StoredSlackConnection>>,
    granted_scopes: Mutex<BTreeMap<String, Vec<String>>>,
    name_cache: Mutex<SlackNameCache>,
    last_maintenance_at_ms: AtomicU64,
    app_event_sink: crate::app_event_sink::AppEventSinkSlot,
}

impl SlackChannelManager {
    /// Remembers a workspace name that another read already loaded, for provenance notes.
    pub fn record_team_name(&self, connection_id: &str, team_id: &str, name: &str) {
        let mut cache = self.name_cache.lock().unwrap_or_else(|p| p.into_inner());
        SlackNameCache::insert_bounded(
            &mut cache.teams,
            (connection_id.to_owned(), team_id.to_owned()),
            name,
        );
    }

    /// Returns a remembered Slack workspace name, if known (memory only).
    pub fn cached_team_name(&self, connection_id: &str, team_id: &str) -> Option<String> {
        self.name_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .teams
            .get(&(connection_id.to_owned(), team_id.to_owned()))
            .cloned()
    }

    /// Opportunistically caches a Slack channel display name for non-blocking provenance lookup.
    pub fn record_channel_name(&self, connection_id: &str, channel_id: &str, name: &str) {
        let mut cache = self.name_cache.lock().unwrap_or_else(|p| p.into_inner());
        SlackNameCache::insert_bounded(
            &mut cache.channels,
            (connection_id.to_owned(), channel_id.to_owned()),
            name,
        );
    }

    /// Opportunistically caches a Slack user display name for non-blocking provenance lookup.
    pub fn record_user_name(&self, connection_id: &str, user_id: &str, name: &str) {
        let mut cache = self.name_cache.lock().unwrap_or_else(|p| p.into_inner());
        SlackNameCache::insert_bounded(
            &mut cache.users,
            (connection_id.to_owned(), user_id.to_owned()),
            name,
        );
    }

    /// Returns a previously cached Slack channel name, if known (never performs network I/O).
    pub fn cached_channel_name(&self, connection_id: &str, channel_id: &str) -> Option<String> {
        self.name_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .channels
            .get(&(connection_id.to_owned(), channel_id.to_owned()))
            .cloned()
    }

    /// Returns a previously cached Slack user display name, if known (never performs network I/O).
    pub fn cached_user_name(&self, connection_id: &str, user_id: &str) -> Option<String> {
        self.name_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .users
            .get(&(connection_id.to_owned(), user_id.to_owned()))
            .cloned()
    }

    /// Opportunistically extracts channel and user display names from a Slack tool response.
    pub fn record_names_from_tool_output(&self, connection_id: &str, output: &serde_json::Value) {
        let parsed = output
            .get("untrustedData")
            .and_then(serde_json::Value::as_str)
            .and_then(|framed| {
                let first_nl = framed.find('\n')?;
                let last_nl = framed.rfind('\n')?;
                if last_nl <= first_nl {
                    return None;
                }
                serde_json::from_str::<serde_json::Value>(&framed[first_nl + 1..last_nl]).ok()
            });
        let root = parsed.as_ref().unwrap_or(output);
        if let Some(channels) = root.get("channels").and_then(serde_json::Value::as_array) {
            for ch in channels {
                if let (Some(id), Some(name)) = (
                    ch.get("id").and_then(serde_json::Value::as_str),
                    ch.get("name").and_then(serde_json::Value::as_str),
                ) {
                    self.record_channel_name(connection_id, id, name);
                }
            }
        }
        for key in ["members", "users"] {
            if let Some(users) = root.get(key).and_then(serde_json::Value::as_array) {
                for u in users {
                    let Some(id) = u.get("id").and_then(serde_json::Value::as_str) else {
                        continue;
                    };
                    let name = u
                        .get("displayName")
                        .or_else(|| u.get("realName"))
                        .or_else(|| u.get("name"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(name) = name {
                        self.record_user_name(connection_id, id, name);
                    }
                }
            }
        }
    }
    /// Records scopes observed on a Web API response for this connection.
    pub fn record_granted_scopes(&self, connection_id: &str, scopes: Vec<String>) {
        self.granted_scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(connection_id.to_owned(), scopes);
    }

    /// Forgets observations from an earlier connection instance.
    pub fn clear_granted_scopes(&self, connection_id: &str) {
        self.granted_scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(connection_id);
    }

    /// Returns no report until a response carried the scopes header.
    pub fn scope_report(&self, connection_id: &str) -> Option<goat2_contracts::SlackScopeReport> {
        let scopes = self
            .granted_scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        scopes
            .get(connection_id)
            .map(|values| goat2_contracts::SlackScopeReport::from_header(Some(&values.join(","))))
    }

    pub fn new(
        secret_store: Arc<dyn SecretStore>,
        leases: Arc<SlackLeaseCoordinator>,
        dedup: Arc<SlackDedupStore>,
        outbox: Arc<SlackOutboxLedger>,
        auth: Arc<SlackAuthGuard>,
    ) -> Self {
        Self {
            secret_store,
            leases,
            dedup,
            outbox,
            auth,
            config_store: None,
            token_verifier: None,
            connections: Mutex::new(BTreeMap::new()),
            granted_scopes: Mutex::new(BTreeMap::new()),
            name_cache: Mutex::new(SlackNameCache::default()),
            last_maintenance_at_ms: AtomicU64::new(0),
            app_event_sink: crate::app_event_sink::AppEventSinkSlot::default(),
        }
    }

    /// Opens a durable manager storing SQLite state in `<state_dir>/state.sqlite` (e.g.
    /// `~/.goat2/channels/slack/state.sqlite`) and secrets in `secrets_dir`.
    ///
    /// Restores persisted connection metadata from `slack_connections` and seeds `lease_backend`
    /// above the highest observed outbox lease fence so restarts never regress fencing tokens.
    pub fn open_at(
        state_dir: impl AsRef<Path>,
        secrets_dir: impl AsRef<Path>,
        lease_backend: Arc<dyn SlackLeaseBackend>,
    ) -> Result<Self, SlackManagerError> {
        let sqlite_path = state_dir.as_ref().join("state.sqlite");
        let secret_store: Arc<dyn SecretStore> =
            Arc::new(FileSecretStore::open(secrets_dir.as_ref().to_path_buf())?);
        let dedup = Arc::new(SlackDedupStore::open(&sqlite_path)?);
        let outbox = Arc::new(SlackOutboxLedger::open(&sqlite_path)?);
        let auth = Arc::new(SlackAuthGuard::open(&sqlite_path)?);
        let config_store = Arc::new(SlackConfigStore::open(&sqlite_path)?);

        let max_fence = outbox.max_observed_fence()?;
        lease_backend.seed_min_fence(max_fence);
        let leases = Arc::new(SlackLeaseCoordinator::new(lease_backend));

        let mut restored = BTreeMap::new();
        let mut names = SlackNameCache::default();
        for record in config_store.load_all()? {
            let mut stored = StoredSlackConnection::from_persisted(record);
            let user_token = user_token_secret_name(&stored.connection_id);
            stored.has_user_token = secret_store
                .get(&user_token)?
                .is_some_and(|b| !b.is_empty());
            if let (Some(team), Some(name)) = (&stored.team_id, &stored.team_name) {
                SlackNameCache::insert_bounded(
                    &mut names.teams,
                    (stored.connection_id.clone(), team.clone()),
                    name,
                );
            }
            restored.insert(stored.connection_id.clone(), stored);
        }

        Ok(Self {
            secret_store,
            leases,
            dedup,
            outbox,
            auth,
            config_store: Some(config_store),
            token_verifier: None,
            connections: Mutex::new(restored),
            granted_scopes: Mutex::new(BTreeMap::new()),
            name_cache: Mutex::new(names),
            last_maintenance_at_ms: AtomicU64::new(0),
            app_event_sink: crate::app_event_sink::AppEventSinkSlot::default(),
        })
    }

    /// The late-bound destination for app events authorized by this manager.
    pub fn app_event_sink_slot(&self) -> crate::app_event_sink::AppEventSinkSlot {
        self.app_event_sink.clone()
    }

    /// Installs a pluggable [`SlackTokenVerifier`] invoked on token configuration and `test_ping`.
    pub fn with_token_verifier(mut self, verifier: Arc<dyn SlackTokenVerifier>) -> Self {
        self.token_verifier = Some(verifier);
        self
    }

    pub fn leases(&self) -> &Arc<SlackLeaseCoordinator> {
        &self.leases
    }

    pub fn dedup(&self) -> &Arc<SlackDedupStore> {
        &self.dedup
    }

    pub fn outbox(&self) -> &Arc<SlackOutboxLedger> {
        &self.outbox
    }

    pub fn auth(&self) -> &Arc<SlackAuthGuard> {
        &self.auth
    }

    /// Best-effort SQLite hygiene on the shared Slack `state.sqlite` database: bounded
    /// incremental vacuum + non-blocking WAL checkpoint. Never stalls event ingestion or leases.
    pub fn maintain_sqlite(&self, truncate: bool) {
        self.dedup.maintain(truncate);
    }

    /// Prunes expired dedup keys, expired/consumed link codes, and terminal outbox rows older
    /// than [`outbox::SLACK_OUTBOX_TERMINAL_RETENTION_MS`], then runs [`Self::maintain_sqlite`].
    pub fn prune_and_maintain(
        &self,
        now_ms: u64,
        truncate: bool,
    ) -> Result<SlackMaintenanceReport, SlackManagerError> {
        let dedup_pruned = self.dedup.prune_expired(now_ms)?;
        let link_codes_pruned = self.auth.prune_expired_link_codes(now_ms)?;
        let outbox_pruned = match now_ms.checked_sub(outbox::SLACK_OUTBOX_TERMINAL_RETENTION_MS) {
            Some(cutoff) => self.outbox.prune_terminal(cutoff)?,
            None => 0,
        };
        self.maintain_sqlite(truncate);
        self.last_maintenance_at_ms
            .store(now_ms.max(1), Ordering::Relaxed);
        Ok(SlackMaintenanceReport {
            dedup_pruned,
            link_codes_pruned,
            outbox_pruned,
        })
    }

    fn maybe_prune_periodic(&self, now_ms: u64) {
        let last = self.last_maintenance_at_ms.load(Ordering::Relaxed);
        if last != 0 && now_ms < last.saturating_add(SLACK_PERIODIC_PRUNE_INTERVAL_MS) {
            return;
        }
        if self
            .last_maintenance_at_ms
            .compare_exchange(last, now_ms.max(1), Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        if let Err(err) = self.prune_and_maintain(now_ms, false) {
            tracing::warn!(%err, "periodic slack sqlite maintenance failed");
        }
    }

    /// Redacts `raw` against this connection's stored secrets and every Slack token form.
    pub fn redact_error(&self, connection_id: &str, raw: &str) -> String {
        self.redact_for_connection(connection_id, raw)
    }

    /// Records a redacted error under `status` (for example `Reconnecting` after the bridge dropped).
    pub fn record_error_status(
        &self,
        connection_id: &str,
        status: SlackConnectionStatus,
        raw_error: &str,
    ) -> Result<String, SlackManagerError> {
        self.record_error_with_status(connection_id, status, raw_error)
    }

    /// Records a redacted error against `connection_id` (useful for Socket Mode transport errors).
    pub fn record_error(
        &self,
        connection_id: &str,
        raw_error: &str,
    ) -> Result<String, SlackManagerError> {
        self.record_error_with_status(connection_id, SlackConnectionStatus::Error, raw_error)
    }

    fn ensure_exists(&self, connection_id: &str) -> Result<(), SlackManagerError> {
        let map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map.contains_key(connection_id) {
            Ok(())
        } else {
            Err(SlackManagerError::ConnectionNotFound(
                connection_id.to_owned(),
            ))
        }
    }

    fn ensure_enabled(&self, connection_id: &str) -> Result<(), SlackManagerError> {
        let map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match map.get(connection_id) {
            Some(conn) if conn.enabled => Ok(()),
            Some(_) => Err(SlackManagerError::ConnectionDisabled(
                connection_id.to_owned(),
            )),
            None => Err(SlackManagerError::ConnectionNotFound(
                connection_id.to_owned(),
            )),
        }
    }

    fn ensure_required_credentials(&self, connection_id: &str) -> Result<(), SlackManagerError> {
        let has_app = self.has_secret(&app_token_secret_name(connection_id))?;
        let has_bot = self.has_secret(&bot_token_secret_name(connection_id))?;
        match (has_app, has_bot) {
            (true, true) => Ok(()),
            (false, false) => Err(SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "app_token and bot_token",
            }),
            (false, true) => Err(SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "app_token",
            }),
            (true, false) => Err(SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "bot_token",
            }),
        }
    }

    fn has_secret(&self, name: &str) -> Result<bool, SlackManagerError> {
        Ok(self
            .secret_store
            .get(name)?
            .is_some_and(|bytes| !bytes.is_empty()))
    }

    fn get_secret_string(&self, name: &str) -> Result<Option<String>, SlackManagerError> {
        let Some(bytes) = self.secret_store.get(name)? else {
            return Ok(None);
        };
        let value = String::from_utf8(bytes).map_err(|_| {
            SlackManagerError::InvalidToken("stored secret is not valid UTF-8".into())
        })?;
        Ok(non_empty_trimmed(value))
    }

    fn verify_tokens_redacted(
        &self,
        verifier: &dyn SlackTokenVerifier,
        connection_id: &str,
        app_token: &str,
        bot_token: &str,
        extra_signing_secret: Option<&str>,
    ) -> Result<VerifiedSlackIdentity, SlackManagerError> {
        let mut secrets = self.connection_secret_values(connection_id);
        secrets.push(app_token.to_owned());
        secrets.push(bot_token.to_owned());
        if let Some(sig) = extra_signing_secret {
            secrets.push(sig.to_owned());
        }
        let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();

        match verifier.verify(app_token, bot_token) {
            Ok(identity) => {
                let team_id = identity.team_id.trim().to_owned();
                let bot_user_id = identity.bot_user_id.trim().to_owned();
                if team_id.is_empty() || bot_user_id.is_empty() {
                    return Err(SlackManagerError::InvalidToken(
                        "verified Slack identity missing team_id or bot_user_id".into(),
                    ));
                }
                Ok(VerifiedSlackIdentity {
                    team_id,
                    bot_user_id,
                    team_name: identity.team_name.and_then(non_empty_trimmed),
                })
            }
            Err(err) => {
                let raw = match err {
                    SlackManagerError::InvalidToken(msg) => msg,
                    other => other.to_string(),
                };
                let redacted = redact_slack_error(&raw, &secret_refs);
                Err(SlackManagerError::InvalidToken(redacted))
            }
        }
    }

    fn persist_connection(&self, stored: &StoredSlackConnection) -> Result<(), SlackManagerError> {
        if let Some(store) = &self.config_store {
            // A status or delivery snapshot can outlive removal and even reuse of this ID.
            // Never recreate a deleted row or overwrite a newer team's settings on reopen.
            let map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(current) = map.get(&stored.connection_id) {
                store.upsert(&current.to_persisted())?;
            }
        }
        Ok(())
    }

    fn connection_secret_values(&self, connection_id: &str) -> Vec<String> {
        [
            app_token_secret_name(connection_id),
            bot_token_secret_name(connection_id),
            signing_secret_name(connection_id),
            user_token_secret_name(connection_id),
        ]
        .into_iter()
        .filter_map(|name| self.secret_store.get(&name).ok().flatten())
        .filter_map(|bytes| String::from_utf8(bytes).ok())
        .filter(|s| !s.is_empty())
        .collect()
    }

    fn redact_for_connection(&self, connection_id: &str, raw: &str) -> String {
        let secrets = self.connection_secret_values(connection_id);
        let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        redact_slack_error(raw, &refs)
    }

    fn record_error_with_status(
        &self,
        connection_id: &str,
        status: SlackConnectionStatus,
        raw_error: &str,
    ) -> Result<String, SlackManagerError> {
        let redacted = self.redact_for_connection(connection_id, raw_error);
        self.set_status(connection_id, status, Some(redacted.clone()))?;
        Ok(redacted)
    }

    fn set_status(
        &self,
        connection_id: &str,
        status: SlackConnectionStatus,
        last_error: Option<String>,
    ) -> Result<StoredSlackConnection, SlackManagerError> {
        let updated = {
            let mut map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let conn = map
                .get_mut(connection_id)
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?;
            conn.status = status;
            conn.last_error = last_error;
            conn.clone()
        };
        self.persist_connection(&updated)?;
        Ok(updated)
    }

    /// Updates the in-memory status of an enabled managed OAuth Slack connection (no BYOB
    /// `app_token`) to track the shared managed bridge websocket state (#5818).
    ///
    /// Never overwrites `Disabled` or explicit `Error` states and never modifies BYOB Socket Mode
    /// connections. Returns `true` when the status changed.
    pub fn set_managed_transport_status(&self, connection_id: &str, connected: bool) -> bool {
        if self
            .has_secret(&app_token_secret_name(connection_id))
            .unwrap_or(true)
        {
            return false;
        }
        let mut map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(conn) = map.get_mut(connection_id) else {
            return false;
        };
        if !conn.enabled
            || matches!(
                conn.status,
                SlackConnectionStatus::Disabled | SlackConnectionStatus::Error
            )
        {
            return false;
        }
        let next = if connected {
            if matches!(
                conn.status,
                SlackConnectionStatus::Connecting | SlackConnectionStatus::Reconnecting
            ) {
                Some(SlackConnectionStatus::Connected)
            } else {
                None
            }
        } else if matches!(
            conn.status,
            SlackConnectionStatus::Connected | SlackConnectionStatus::Connecting
        ) {
            Some(SlackConnectionStatus::Reconnecting)
        } else {
            None
        };
        let Some(next_status) = next else {
            return false;
        };
        conn.status = next_status;
        if next_status == SlackConnectionStatus::Connected {
            conn.last_error = None;
        }
        true
    }

    fn record_delivery_error(
        &self,
        connection_id: &str,
        code: &str,
        secret_refs: &[&str],
        channel_id: Option<String>,
        now_ms: u64,
    ) {
        let mut live_secrets = self.connection_secret_values(connection_id);
        for secret in secret_refs {
            if !secret.is_empty() && !live_secrets.iter().any(|s| s == secret) {
                live_secrets.push((*secret).to_owned());
            }
        }
        let all_secret_refs: Vec<&str> = live_secrets.iter().map(String::as_str).collect();
        let redacted_code = redact_slack_error(code, &all_secret_refs);
        let updated = {
            let mut map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(conn) = map.get_mut(connection_id) {
                let at = DateTime::<Utc>::from_timestamp_millis(now_ms as i64)
                    .map(|dt| dt.to_rfc3339())
                    .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned());
                conn.last_delivery_error = Some(SlackDeliveryError {
                    code: redacted_code,
                    at,
                    channel_id,
                });
                Some(conn.clone())
            } else {
                None
            }
        };
        if let Some(stored) = updated {
            let _ = self.persist_connection(&stored);
        }
    }

    fn build_public_config(
        &self,
        stored: &StoredSlackConnection,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let has_app_token = self.has_secret(&app_token_secret_name(&stored.connection_id))?;
        let has_bot_token = self.has_secret(&bot_token_secret_name(&stored.connection_id))?;
        let has_signing_secret = self.has_secret(&signing_secret_name(&stored.connection_id))?;
        let lease = self.leases.state(&stored.connection_id, now_ms)?;
        let mut last_error = stored.last_error.clone();
        let conflicted_channels = conflicting_slack_binding_channels(&stored.bot_bindings);
        if !conflicted_channels.is_empty() {
            let routing_conflict = format!(
                "Conflicting Slack bot routing for channel{} {}: multiple bots are assigned. Remove duplicate bindings.",
                if conflicted_channels.len() == 1 {
                    ""
                } else {
                    "s"
                },
                conflicted_channels.join(", ")
            );
            last_error = Some(match last_error {
                Some(existing) if existing.contains(&routing_conflict) => existing,
                Some(existing) if !existing.trim().is_empty() => {
                    format!("{existing}\n{routing_conflict}")
                }
                _ => routing_conflict,
            });
        }
        Ok(SlackConnectionConfig {
            connection_id: stored.connection_id.clone(),
            enabled: stored.enabled,
            has_app_token,
            has_bot_token,
            has_signing_secret,
            team_id: stored.team_id.clone(),
            bot_user_id: stored.bot_user_id.clone(),
            auth_mode: stored.auth_mode,
            unlinked_runtime_mode_ceiling: stored.unlinked_runtime_mode_ceiling.clone(),
            channel_scope: stored.channel_scope,
            allowed_channel_ids: stored.allowed_channel_ids.clone(),
            bot_bindings: stored.bot_bindings.clone(),
            status: stored.status,
            last_error,
            last_delivery_error: stored.last_delivery_error.clone(),
            lease,
            tool_opt_ins: stored.tool_opt_ins.clone(),
            has_user_token: stored.has_user_token,
            scope_report: self.scope_report(&stored.connection_id),
        })
    }
}

fn validate_connection_id(raw: &str) -> Result<&str, SlackManagerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains(['/', '\\', '\0'])
        || trimmed.contains("..")
        || trimmed.len() > 128
    {
        return Err(SlackManagerError::InvalidConnectionId(raw.to_owned()));
    }
    Ok(trimmed)
}

/// Parses a DM account-linking command of the form `link <CODE>` (case-insensitive `link`
/// followed by whitespace and a single code token).
pub fn parse_dm_link_code(text: &str) -> Option<&str> {
    let mut parts = text.split_whitespace();
    let cmd = parts.next()?;
    if !cmd.eq_ignore_ascii_case("link") {
        return None;
    }
    let code = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some(code)
}

fn is_own_or_app_message(cfg: &SlackConnectionConfig, event: &SlackInboundEvent) -> bool {
    let present = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.trim().is_empty());
    let own_user = cfg
        .bot_user_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|bot| !bot.is_empty() && bot == event.user_id.trim());
    own_user || present(&event.bot_id) || present(&event.app_id)
}

fn build_message_dedup_key(team_id: &str, channel_id: &str, message_ts: &str) -> Option<String> {
    let team = team_id.trim();
    let channel = channel_id.trim();
    let ts = message_ts.trim();
    if team.is_empty() || channel.is_empty() || ts.is_empty() {
        None
    } else {
        Some(format!("{team}:{channel}:{ts}"))
    }
}

fn non_empty_trimmed(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(test)]
mod scope_report_tests {
    use super::tests_support::{T0, configure_ready_connection, new_test_manager};

    #[test]
    fn scope_report_is_unknown_until_observed_and_is_connection_scoped() {
        let (_dir, manager) = new_test_manager();
        configure_ready_connection(&manager, "slack-scopes", None);
        assert!(manager.scope_report("slack-scopes").is_none());
        manager.record_granted_scopes("slack-scopes", vec!["chat:write".into()]);
        let report = manager
            .get_connection("slack-scopes", T0)
            .unwrap()
            .unwrap()
            .scope_report
            .unwrap();
        assert_eq!(report.holds("chat:write"), Some(true));
        assert!(manager.scope_report("another").is_none());
    }
}
