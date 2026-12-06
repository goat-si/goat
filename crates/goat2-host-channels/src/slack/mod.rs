//! Host-side Slack channel core: control-plane lease fencing, 24h dual deduplication, durable
//! outbox ledger, `linked`-default identity guard, write-only secret handling, and connection
//! lifecycle hooks.

pub mod auth;
pub mod chunk;
pub mod config_store;
pub mod conversations;
pub mod dedup;
pub mod lease;
pub mod outbox;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_support;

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
    validate_bot_bindings,
};
use self::config_store::{PersistedSlackConnection, SlackConfigStore, SlackConfigStoreError};
use self::dedup::{DedupMatchKind, SlackDedupError, SlackDedupStore};
use self::lease::{LeaseError, SlackLeaseBackend, SlackLeaseCoordinator};
use self::outbox::{OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxError, SlackOutboxLedger};

pub use self::chunk::{SLACK_CHUNK_UTF16_UNITS, chunk_slack_text};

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
    configure_auto_vacuum(conn)?;
    if wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        conn.pragma_update(None, "journal_size_limit", SQLITE_JOURNAL_SIZE_LIMIT_BYTES)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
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
    pub clear_credentials: bool,
}

impl std::fmt::Debug for SlackCredentialsUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackCredentialsUpdate")
            .field("has_app_token", &self.app_token.is_some())
            .field("has_bot_token", &self.bot_token.is_some())
            .field("has_signing_secret", &self.signing_secret.is_some())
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
#[derive(Debug, Clone)]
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
    pub channel_id: String,
    /// Explicit DM flag derived from Slack's `surface === "dm"` / `channel_type === "im"`.
    pub is_direct_message: bool,
    pub user_id: String,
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
    bot_user_id: Option<String>,
    auth_mode: SlackAuthMode,
    unlinked_runtime_mode_ceiling: RuntimeMode,
    channel_scope: SlackChannelScope,
    allowed_channel_ids: Vec<String>,
    bot_bindings: Vec<SlackBotBinding>,
    status: SlackConnectionStatus,
    last_error: Option<String>,
    last_delivery_error: Option<SlackDeliveryError>,
}

impl StoredSlackConnection {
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
            bot_user_id: record.bot_user_id,
            auth_mode: record.auth_mode,
            unlinked_runtime_mode_ceiling: record.unlinked_runtime_mode_ceiling,
            channel_scope: record.channel_scope,
            allowed_channel_ids: record.allowed_channel_ids,
            bot_bindings: record.bot_bindings,
            status,
            last_error: record.last_error,
            last_delivery_error: record.last_delivery_error,
        }
    }

    fn to_persisted(&self) -> PersistedSlackConnection {
        PersistedSlackConnection {
            connection_id: self.connection_id.clone(),
            enabled: self.enabled,
            team_id: self.team_id.clone(),
            bot_user_id: self.bot_user_id.clone(),
            auth_mode: self.auth_mode,
            unlinked_runtime_mode_ceiling: self.unlinked_runtime_mode_ceiling.clone(),
            channel_scope: self.channel_scope,
            allowed_channel_ids: self.allowed_channel_ids.clone(),
            bot_bindings: self.bot_bindings.clone(),
            last_error: self.last_error.clone(),
            last_delivery_error: self.last_delivery_error.clone(),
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
pub struct SlackChannelManager {
    secret_store: Arc<dyn SecretStore>,
    leases: Arc<SlackLeaseCoordinator>,
    dedup: Arc<SlackDedupStore>,
    outbox: Arc<SlackOutboxLedger>,
    auth: Arc<SlackAuthGuard>,
    config_store: Option<Arc<SlackConfigStore>>,
    token_verifier: Option<Arc<dyn SlackTokenVerifier>>,
    connections: Mutex<BTreeMap<String, StoredSlackConnection>>,
    last_maintenance_at_ms: AtomicU64,
}

impl SlackChannelManager {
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
            last_maintenance_at_ms: AtomicU64::new(0),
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
        for record in config_store.load_all()? {
            let stored = StoredSlackConnection::from_persisted(record);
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
            last_maintenance_at_ms: AtomicU64::new(0),
        })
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

    /// Issues a one-time DM link code (`link <CODE>`) for `(connection_id, goat_account_id)`
    /// with the fail-closed default runtime mode ceiling (`approval-required`).
    pub fn issue_link_code(
        &self,
        connection_id: &str,
        goat_account_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedLinkCode, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self
            .auth
            .issue_link_code(connection_id, goat_account_id, now_ms, ttl_ms)?)
    }

    /// Issues a one-time DM link code carrying a runtime mode ceiling clamped by `issuer_ceiling`.
    pub fn issue_link_code_with_ceiling(
        &self,
        connection_id: &str,
        goat_account_id: &str,
        requested_ceiling: RuntimeMode,
        issuer_ceiling: RuntimeMode,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedLinkCode, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self.auth.issue_link_code_with_ceiling(
            connection_id,
            goat_account_id,
            requested_ceiling,
            issuer_ceiling,
            now_ms,
            ttl_ms,
        )?)
    }

    /// Removes a Slack user identity link for `connection_id`.
    pub fn unlink_user(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
    ) -> Result<bool, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self
            .auth
            .unlink_user(connection_id, team_id, slack_user_id)?)
    }

    /// Lists all linked Slack users for `connection_id`.
    pub fn list_linked_users(
        &self,
        connection_id: &str,
    ) -> Result<Vec<LinkedSlackUser>, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self.auth.list_linked_users(connection_id)?)
    }

    /// Creates or updates a Slack connection's configuration and write-only credentials.
    ///
    /// New connections default to [`SlackAuthMode::Linked`] and
    /// `unlinked_runtime_mode_ceiling = RuntimeMode::ApprovalRequired`.
    /// When a [`SlackTokenVerifier`] is installed and credentials are updated or `enabled` is
    /// true, tokens are verified before being persisted.
    pub fn configure_connection(
        &self,
        req: SlackConfigureRequest,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let connection_id = validate_connection_id(&req.connection_id)?;

        if let Some(bindings) = &req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }

        let clear_credentials = req
            .credentials
            .as_ref()
            .is_some_and(|creds| creds.clear_credentials);
        let tokens_updated = req.credentials.as_ref().is_some_and(|creds| {
            creds
                .app_token
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || creds
                    .bot_token
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
        });

        let mut verified_identity: Option<VerifiedSlackIdentity> = None;
        if let Some(verifier) = &self.token_verifier
            && (tokens_updated || req.enabled)
        {
            let effective_app = req
                .credentials
                .as_ref()
                .and_then(|c| c.app_token.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    if clear_credentials {
                        None
                    } else {
                        self.get_secret_string(&app_token_secret_name(connection_id))
                            .ok()
                            .flatten()
                    }
                });
            let effective_bot = req
                .credentials
                .as_ref()
                .and_then(|c| c.bot_token.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    if clear_credentials {
                        None
                    } else {
                        self.get_secret_string(&bot_token_secret_name(connection_id))
                            .ok()
                            .flatten()
                    }
                });

            let (app_token, bot_token) = match (effective_app, effective_bot) {
                (Some(app), Some(bot)) => (app, bot),
                (None, None) => {
                    return Err(SlackManagerError::MissingCredentials {
                        connection_id: connection_id.to_owned(),
                        missing: "app_token and bot_token",
                    });
                }
                (None, Some(_)) => {
                    return Err(SlackManagerError::MissingCredentials {
                        connection_id: connection_id.to_owned(),
                        missing: "app_token",
                    });
                }
                (Some(_), None) => {
                    return Err(SlackManagerError::MissingCredentials {
                        connection_id: connection_id.to_owned(),
                        missing: "bot_token",
                    });
                }
            };

            let extra_signing = req
                .credentials
                .as_ref()
                .and_then(|c| c.signing_secret.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let identity = self.verify_tokens_redacted(
                verifier.as_ref(),
                connection_id,
                &app_token,
                &bot_token,
                extra_signing,
            )?;

            let requested_team = req.team_id.clone().and_then(non_empty_trimmed);
            let existing_team = {
                let map = self
                    .connections
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                map.get(connection_id).and_then(|c| c.team_id.clone())
            };
            if let Some(expected_team) = requested_team {
                if expected_team != identity.team_id {
                    return Err(SlackManagerError::WorkspaceMismatch {
                        expected: expected_team,
                        actual: identity.team_id,
                    });
                }
            } else if !clear_credentials
                && let Some(expected_team) = existing_team
                && expected_team != identity.team_id
            {
                return Err(SlackManagerError::WorkspaceMismatch {
                    expected: expected_team,
                    actual: identity.team_id,
                });
            }
            verified_identity = Some(identity);
        }

        if let Some(creds) = &req.credentials {
            let consume_lock = self.secret_store.consume_lock();
            let _lock = consume_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if creds.clear_credentials {
                self.secret_store
                    .remove(&app_token_secret_name(connection_id))?;
                self.secret_store
                    .remove(&bot_token_secret_name(connection_id))?;
                self.secret_store
                    .remove(&signing_secret_name(connection_id))?;
            }
            if let Some(token) = creds.app_token.as_deref().map(str::trim)
                && !token.is_empty()
            {
                self.secret_store
                    .set(&app_token_secret_name(connection_id), token.as_bytes())?;
            }
            if let Some(token) = creds.bot_token.as_deref().map(str::trim)
                && !token.is_empty()
            {
                self.secret_store
                    .set(&bot_token_secret_name(connection_id), token.as_bytes())?;
            }
            if let Some(secret) = creds.signing_secret.as_deref().map(str::trim)
                && !secret.is_empty()
            {
                self.secret_store
                    .set(&signing_secret_name(connection_id), secret.as_bytes())?;
            }
        }

        let stored = {
            let mut map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry =
                map.entry(connection_id.to_owned())
                    .or_insert_with(|| StoredSlackConnection {
                        connection_id: connection_id.to_owned(),
                        enabled: false,
                        team_id: None,
                        bot_user_id: None,
                        auth_mode: SlackAuthMode::Linked,
                        unlinked_runtime_mode_ceiling: default_unlinked_runtime_mode_ceiling(),
                        channel_scope: SlackChannelScope::All,
                        allowed_channel_ids: Vec::new(),
                        bot_bindings: Vec::new(),
                        status: SlackConnectionStatus::Disabled,
                        last_error: None,
                        last_delivery_error: None,
                    });

            entry.enabled = req.enabled;
            if let Some(team_id) = req.team_id {
                entry.team_id = non_empty_trimmed(team_id);
            }
            if let Some(bot_user_id) = req.bot_user_id {
                entry.bot_user_id = non_empty_trimmed(bot_user_id);
            }
            if let Some(identity) = verified_identity {
                entry.team_id = Some(identity.team_id);
                entry.bot_user_id = Some(identity.bot_user_id);
            }
            if let Some(auth_mode) = req.auth_mode {
                entry.auth_mode = auth_mode;
            }
            if let Some(ceiling) = req.unlinked_runtime_mode_ceiling {
                entry.unlinked_runtime_mode_ceiling = ceiling;
            }
            if let Some(allowed) = req.allowed_channel_ids {
                entry.allowed_channel_ids =
                    allowed.into_iter().filter_map(non_empty_trimmed).collect();
                if req.channel_scope.is_none() {
                    entry.channel_scope =
                        SlackChannelScope::resolve(None, &entry.allowed_channel_ids);
                }
            }
            if let Some(scope) = req.channel_scope {
                entry.channel_scope = scope;
            }
            if let Some(bindings) = req.bot_bindings {
                entry.bot_bindings = bindings;
            }
            if !entry.enabled {
                entry.status = SlackConnectionStatus::Disabled;
            }
            entry.clone()
        };

        self.persist_connection(&stored)?;
        self.build_public_config(&stored, now_ms)
    }

    /// Returns a public connection snapshot (tokens never included).
    pub fn get_connection(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<Option<SlackConnectionConfig>, SlackManagerError> {
        let stored = {
            let map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.get(connection_id).cloned()
        };
        match stored {
            Some(conn) => Ok(Some(self.build_public_config(&conn, now_ms)?)),
            None => Ok(None),
        }
    }

    /// Lists all configured Slack connections (tokens never included).
    pub fn list_connections(
        &self,
        now_ms: u64,
    ) -> Result<Vec<SlackConnectionConfig>, SlackManagerError> {
        let stored: Vec<StoredSlackConnection> = {
            let map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.values().cloned().collect()
        };
        let mut out = Vec::with_capacity(stored.len());
        for conn in &stored {
            out.push(self.build_public_config(conn, now_ms)?);
        }
        Ok(out)
    }

    /// Validates stored credentials, acquires the `slack.socket/<connectionId>` lease, transitions
    /// `Connecting -> Connected`, advances the outbox fence, and requeues any stale in-flight
    /// outbox rows from older leases.
    ///
    /// If any post-acquire step (such as advancing the outbox fence) fails, the acquired lease is
    /// immediately released and the connection transitions to [`SlackConnectionStatus::Error`]
    /// with a redacted `last_error`.
    pub fn start_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.ensure_enabled(connection_id)?;
        self.ensure_required_credentials(connection_id)?;

        self.set_status(connection_id, SlackConnectionStatus::Connecting, None)?;

        match self.leases.acquire(connection_id, machine_id, now_ms) {
            Ok(lease) => {
                let post_acquire = (|| -> Result<SlackConnectionConfig, SlackManagerError> {
                    self.outbox
                        .advance_lease_fence(connection_id, lease.lease_seq)?;
                    let _ = self.outbox.mark_stale_in_flight_ambiguous(
                        connection_id,
                        lease.lease_seq,
                        now_ms,
                    )?;
                    let stored =
                        self.set_status(connection_id, SlackConnectionStatus::Connected, None)?;
                    self.maybe_prune_periodic(now_ms);
                    self.build_public_config(&stored, now_ms)
                })();
                match post_acquire {
                    Ok(cfg) => Ok(cfg),
                    Err(err) => {
                        let _ =
                            self.leases
                                .release(connection_id, machine_id, lease.lease_seq, now_ms);
                        let _ = self.record_error_with_status(
                            connection_id,
                            SlackConnectionStatus::Error,
                            &err.to_string(),
                        );
                        Err(err)
                    }
                }
            }
            Err(err) => {
                let status = match &err {
                    LeaseError::HeldByOther { .. } => SlackConnectionStatus::Reconnecting,
                    _ => SlackConnectionStatus::Error,
                };
                let _ = self.record_error_with_status(connection_id, status, &err.to_string());
                Err(SlackManagerError::Lease(err))
            }
        }
    }

    /// Renews the Socket Mode control lease. If the lease was lost or superseded by a higher
    /// fence, transitions status to `Reconnecting` and signals sidecar shutdown.
    pub fn renew_lease(
        &self,
        connection_id: &str,
        machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<SlackLeaseRenewOutcome, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        match self
            .leases
            .renew(connection_id, machine_id, lease_seq, now_ms)
        {
            Ok(state) => {
                self.set_status(connection_id, SlackConnectionStatus::Connected, None)?;
                self.maybe_prune_periodic(now_ms);
                Ok(SlackLeaseRenewOutcome::Renewed(state))
            }
            Err(err) => {
                let redacted = self.redact_for_connection(connection_id, &err.to_string());
                let _ = self.set_status(
                    connection_id,
                    SlackConnectionStatus::Reconnecting,
                    Some(redacted.clone()),
                );
                Ok(SlackLeaseRenewOutcome::Lost {
                    shutdown_sidecar: true,
                    reason: redacted,
                })
            }
        }
    }

    /// Releases the Socket Mode lease (when held by `machine_id`) and transitions to `Disabled`.
    pub fn stop_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        if let Some(current) = self.leases.state(connection_id, now_ms)?
            && current.active
            && current.holder_machine_id.as_deref() == Some(machine_id)
        {
            let _ = self
                .leases
                .release(connection_id, machine_id, current.lease_seq, now_ms);
        }
        let stored = self.set_status(connection_id, SlackConnectionStatus::Disabled, None)?;
        self.build_public_config(&stored, now_ms)
    }

    /// Reconnects a connection by releasing any lease held by `machine_id` (forcing a strictly
    /// monotonic `lease_seq` bump), clearing transient error state, and reacquiring the lease.
    pub fn reconnect_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.ensure_enabled(connection_id)?;
        self.ensure_required_credentials(connection_id)?;

        self.set_status(connection_id, SlackConnectionStatus::Reconnecting, None)?;
        let current = match self.leases.state(connection_id, now_ms) {
            Ok(state) => state,
            Err(err) => {
                let _ = self.record_error_with_status(
                    connection_id,
                    SlackConnectionStatus::Error,
                    &err.to_string(),
                );
                return Err(SlackManagerError::Lease(err));
            }
        };
        if let Some(current) = current
            && current.holder_machine_id.as_deref() == Some(machine_id)
        {
            let _ = self
                .leases
                .release(connection_id, machine_id, current.lease_seq, now_ms);
        }
        self.start_connection(connection_id, machine_id, now_ms)
    }

    /// Verifies credential presence (and invokes [`SlackTokenVerifier`] when installed) plus
    /// lease/connection readiness without ever exposing raw tokens.
    pub fn test_ping(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<SlackPingReport, SlackManagerError> {
        let mut stored = {
            let map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.get(connection_id)
                .cloned()
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?
        };

        if let Some(verifier) = &self.token_verifier {
            let app_token = self.get_secret_string(&app_token_secret_name(connection_id))?;
            let bot_token = self.get_secret_string(&bot_token_secret_name(connection_id))?;
            if let (Some(app_token), Some(bot_token)) = (app_token, bot_token) {
                let identity = match self.verify_tokens_redacted(
                    verifier.as_ref(),
                    connection_id,
                    &app_token,
                    &bot_token,
                    None,
                ) {
                    Ok(identity) => identity,
                    Err(err) => {
                        let _ = self.record_error_with_status(
                            connection_id,
                            SlackConnectionStatus::Error,
                            &err.to_string(),
                        );
                        return Err(err);
                    }
                };
                if let Some(expected_team) = stored
                    .team_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && expected_team != identity.team_id
                {
                    let err = SlackManagerError::WorkspaceMismatch {
                        expected: expected_team.to_owned(),
                        actual: identity.team_id,
                    };
                    let _ = self.record_error_with_status(
                        connection_id,
                        SlackConnectionStatus::Error,
                        &err.to_string(),
                    );
                    return Err(err);
                }
                {
                    let mut map = self
                        .connections
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Some(conn) = map.get_mut(connection_id) {
                        conn.team_id = Some(identity.team_id);
                        conn.bot_user_id = Some(identity.bot_user_id);
                        stored = conn.clone();
                    }
                }
                self.persist_connection(&stored)?;
            }
        }

        let cfg = self.build_public_config(&stored, now_ms)?;
        let lease_active = cfg.lease.as_ref().is_some_and(|l| l.active);
        let lease_seq = cfg.lease.as_ref().map(|l| l.lease_seq);
        let ready = cfg.enabled
            && cfg.has_app_token
            && cfg.has_bot_token
            && lease_active
            && cfg.status == SlackConnectionStatus::Connected;
        let message = if !cfg.enabled {
            "connection is disabled".to_owned()
        } else if !cfg.has_app_token || !cfg.has_bot_token {
            "missing required Slack tokens".to_owned()
        } else if !lease_active {
            "control lease is not active".to_owned()
        } else if cfg.status != SlackConnectionStatus::Connected {
            format!("connection status is {:?}", cfg.status)
        } else {
            "ready".to_owned()
        };
        Ok(SlackPingReport {
            connection_id: cfg.connection_id,
            ready,
            status: cfg.status,
            has_app_token: cfg.has_app_token,
            has_bot_token: cfg.has_bot_token,
            has_signing_secret: cfg.has_signing_secret,
            lease_active,
            lease_seq,
            message,
        })
    }

    /// The two tokens the Socket Mode bridge needs, read from the write-only secret store. Only
    /// the host's bridge start uses this; the value never reaches a reply, a log or an error.
    pub fn socket_credentials(
        &self,
        connection_id: &str,
    ) -> Result<SlackSocketCredentials, SlackManagerError> {
        self.ensure_required_credentials(connection_id)?;
        let app_token = self
            .get_secret_string(&app_token_secret_name(connection_id))?
            .ok_or_else(|| SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "app_token",
            })?;
        let bot_token = self
            .get_secret_string(&bot_token_secret_name(connection_id))?
            .ok_or_else(|| SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "bot_token",
            })?;
        Ok(SlackSocketCredentials {
            app_token,
            bot_token,
        })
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

    /// Processes an inbound Slack event through:
    /// 1. Monotonic lease fencing (`verify_fence`)
    /// 2. DM `link <CODE>` redemption OR read-only `SlackAuthGuard::authorize`
    /// 3. ONLY after authorization succeeds, 24-hour multi-key deduplication
    ///    (`event_id`, `client_msg_id`, and `team_id:channel_id:message_ts`)
    /// 4. Validated `InputSource::Slack` emission
    pub fn ingest_event(
        &self,
        event: SlackInboundEvent,
        now_ms: u64,
    ) -> Result<SlackIngestOutcome, SlackManagerError> {
        let outcome = self.admit_event(event, now_ms)?;
        if let SlackIngestOutcome::Accepted(accepted) = &outcome {
            self.commit_admitted(&accepted.dedup_keys, now_ms)?;
        }
        Ok(outcome)
    }

    /// Records the dedup keys of an input the host has committed to its log. Until this runs, a
    /// redelivery of the same Slack message is admitted again (the host's own input id keeps the
    /// log from taking it twice).
    pub fn commit_admitted(
        &self,
        keys: &SlackDedupKeys,
        now_ms: u64,
    ) -> Result<(), SlackManagerError> {
        if keys.event_id.is_none() && keys.client_msg_id.is_none() && keys.message_key.is_none() {
            return Ok(());
        }
        self.dedup.check_and_record_with_message_key(
            &keys.connection_id,
            keys.event_id.as_deref(),
            keys.client_msg_id.as_deref(),
            keys.message_key.as_deref(),
            now_ms,
        )?;
        Ok(())
    }

    /// [Self::ingest_event] without recording dedup keys for an accepted message: the host
    /// commits them with [Self::commit_admitted] after the input is on disk.
    pub fn admit_event(
        &self,
        event: SlackInboundEvent,
        now_ms: u64,
    ) -> Result<SlackIngestOutcome, SlackManagerError> {
        let cfg = self
            .get_connection(&event.connection_id, now_ms)?
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(event.connection_id.clone()))?;

        // 1. Fence check first so a stale zombie holder never poisons auth or dedup state.
        if let Err(error) = self.leases.verify_fence(
            &event.connection_id,
            &event.holder_machine_id,
            event.lease_seq,
            now_ms,
        ) {
            return Ok(SlackIngestOutcome::RejectedStaleLease { error });
        }

        // 1b. The bot's own messages (and any bot or app post) never become input: this is the
        // loop guard behind the engine-helper's routing filter.
        if is_own_or_app_message(&cfg, &event) {
            return Ok(SlackIngestOutcome::OwnMessage);
        }

        let message_key =
            build_message_dedup_key(&event.team_id, &event.channel_id, &event.message_ts);

        // 2a. Direct-message `link <CODE>` redemption flow.
        if event.is_direct_message
            && let Some(code) = parse_dm_link_code(&event.text)
        {
            if !cfg.enabled {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::ConnectionDisabled,
                });
            }
            let team_id = event.team_id.trim();
            let channel_id = event.channel_id.trim();
            let user_id = event.user_id.trim();
            if channel_id.is_empty() {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::EmptyChannelId,
                });
            }
            if user_id.is_empty() {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::EmptyUserId,
                });
            }
            let Some(expected_team) = cfg
                .team_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::WorkspaceNotVerified,
                });
            };
            if team_id.is_empty() || expected_team != team_id {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::WorkspaceMismatch {
                        expected: expected_team.to_owned(),
                        actual: team_id.to_owned(),
                    },
                });
            }

            if let Some(matched_by) = self.dedup.check_duplicate(
                &event.connection_id,
                event.event_id.as_deref(),
                event.client_msg_id.as_deref(),
                message_key.as_deref(),
                now_ms,
            )? {
                return Ok(SlackIngestOutcome::Duplicate { matched_by });
            }

            let reply_address = ReplyAddress {
                channel_id: event.channel_id.clone(),
                thread_ts: event.thread_ts.clone(),
                team_id: Some(event.team_id.clone()),
                reply_broadcast: false,
            };
            return match self.auth.redeem_link_code(
                &event.connection_id,
                team_id,
                user_id,
                code,
                now_ms,
            )? {
                RedeemLinkOutcome::Linked { goat_account_id } => {
                    if event
                        .event_id
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                        || event
                            .client_msg_id
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty())
                        || message_key.is_some()
                    {
                        let _ = self.dedup.check_and_record_with_message_key(
                            &event.connection_id,
                            event.event_id.as_deref(),
                            event.client_msg_id.as_deref(),
                            message_key.as_deref(),
                            now_ms,
                        )?;
                    }
                    Ok(SlackIngestOutcome::AccountLinked {
                        goat_account_id,
                        slack_user_id: event.user_id,
                        reply_address,
                    })
                }
                RedeemLinkOutcome::InvalidOrExpired => {
                    Ok(SlackIngestOutcome::LinkCodeRejected { reply_address })
                }
            };
        }

        // 2b. Read-only authorization BEFORE recording dedup keys so denied events or transient
        // auth-store errors never poison deduplication.
        let auth_req = SlackAuthRequest {
            team_id: &event.team_id,
            channel_id: &event.channel_id,
            slack_user_id: &event.user_id,
            is_direct_message: event.is_direct_message,
            requested_runtime_mode: event.requested_runtime_mode,
        };
        let (goat_account_id, linked, effective_runtime_mode, bound_bot_id) =
            match self.auth.authorize(&cfg, &auth_req)? {
                SlackAuthDecision::Denied { reason } => {
                    return Ok(SlackIngestOutcome::Denied { reason });
                }
                SlackAuthDecision::Allowed {
                    goat_account_id,
                    linked,
                    effective_runtime_mode,
                    bound_bot_id,
                } => (
                    goat_account_id,
                    linked,
                    effective_runtime_mode,
                    bound_bot_id,
                ),
            };

        // 3. 24-hour multi-key deduplication (event_id + client_msg_id + team:channel:ts). Only
        // checked here: the keys are recorded by [Self::commit_admitted] once the host has the
        // input on disk, so a failed handoff never drops Slack's redelivery.
        if let Some(matched_by) = self.dedup.check_duplicate(
            &event.connection_id,
            event.event_id.as_deref(),
            event.client_msg_id.as_deref(),
            message_key.as_deref(),
            now_ms,
        )? {
            return Ok(SlackIngestOutcome::Duplicate { matched_by });
        }

        // 4. Emit validated InputSource::Slack + AcceptedSlackInput.
        let reply_address = ReplyAddress {
            channel_id: event.channel_id.clone(),
            thread_ts: event.thread_ts.clone(),
            team_id: Some(event.team_id.clone()),
            reply_broadcast: event.reply_broadcast,
        };
        let dedup_keys = SlackDedupKeys {
            connection_id: event.connection_id.clone(),
            event_id: event.event_id.clone(),
            client_msg_id: event.client_msg_id.clone(),
            message_key: message_key.clone(),
        };
        let input_source = InputSource::Slack {
            connection_id: event.connection_id.clone(),
            team_id: event.team_id,
            channel_id: event.channel_id,
            user_id: event.user_id,
            thread_ts: event.thread_ts,
            message_ts: event.message_ts,
            reply_address,
        };
        Ok(SlackIngestOutcome::Accepted(Box::new(AcceptedSlackInput {
            connection_id: event.connection_id,
            input_source,
            text: event.text,
            goat_account_id,
            linked,
            effective_runtime_mode,
            bound_bot_id,
            dedup_keys,
        })))
    }

    /// Fence-checked idempotent enqueue of an outbound Slack reply into the durable outbox ledger,
    /// one row per chunk of at most [SLACK_CHUNK_UTF16_UNITS] (keys `<key>`, `<key>#1`, ...).
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_reply(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        idempotency_key: impl Into<String>,
        reply_address: ReplyAddress,
        text: impl Into<String>,
        now_ms: u64,
    ) -> Result<Vec<OutboxEnqueueOutcome>, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        self.leases
            .verify_fence(connection_id, holder_machine_id, lease_seq, now_ms)?;
        let key = idempotency_key.into();
        let text = text.into();
        let mut outcomes = Vec::new();
        for (index, chunk) in chunk_slack_text(&text).into_iter().enumerate() {
            let idempotency_key = if index == 0 {
                key.clone()
            } else {
                format!("{key}#{index}")
            };
            outcomes.push(self.outbox.enqueue(
                OutboxEnqueueRequest {
                    connection_id: connection_id.to_owned(),
                    idempotency_key,
                    lease_seq,
                    reply_address: reply_address.clone(),
                    text: chunk,
                    max_attempts: None,
                },
                now_ms,
            )?);
        }
        Ok(outcomes)
    }

    /// Claims and flushes up to `limit` due outbox entries using `deliver`, enforcing lease fencing
    /// before claiming and before each delivery call and redacting any recorded failure.
    pub fn flush_outbox<F>(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
        limit: usize,
        deliver: F,
    ) -> Result<Vec<SlackOutboxEntry>, SlackManagerError>
    where
        F: FnMut(&SlackOutboxEntry) -> SlackDeliveryResult,
    {
        self.flush_outbox_with_clock(
            connection_id,
            holder_machine_id,
            lease_seq,
            limit,
            || now_ms,
            deliver,
        )
    }

    /// Claims and flushes up to `limit` due outbox entries using `deliver`, querying `clock` for
    /// fresh timestamps before claiming, before each delivery call, and when persisting outcomes so
    /// lease expiry mid-batch is detected immediately.
    pub fn flush_outbox_with_clock<C, F>(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        limit: usize,
        mut clock: C,
        mut deliver: F,
    ) -> Result<Vec<SlackOutboxEntry>, SlackManagerError>
    where
        C: FnMut() -> u64,
        F: FnMut(&SlackOutboxEntry) -> SlackDeliveryResult,
    {
        self.ensure_exists(connection_id)?;
        let secrets = self.connection_secret_values(connection_id);
        let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let mut results = Vec::new();
        let mut last_now: Option<u64> = None;

        // One row is claimed right before it is sent: a stop (lease loss, error, crash) between
        // sends leaves the rows not yet sent pending, and only the row in the sender's hands can
        // become ambiguous.
        for _ in 0..limit {
            let claim_now = clock();
            last_now = Some(claim_now);
            self.leases
                .verify_fence(connection_id, holder_machine_id, lease_seq, claim_now)?;
            let Some(entry) = self
                .outbox
                .claim_due(connection_id, lease_seq, claim_now, 1)?
                .pop()
            else {
                break;
            };
            // The fence was checked with a fresh timestamp just before this claim, so a lease
            // that expired during an earlier send stops the batch before this row is taken.
            let delivery = deliver(&entry);
            let outcome_now = clock();
            last_now = Some(outcome_now);
            let updated = match delivery {
                SlackDeliveryResult::Delivered { slack_message_ts } => self.outbox.mark_delivered(
                    &entry.outbox_id,
                    lease_seq,
                    &slack_message_ts,
                    outcome_now,
                )?,
                SlackDeliveryResult::RetryableError {
                    message,
                    retry_after_ms,
                } => {
                    let updated = self.outbox.mark_retryable_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        retry_after_ms,
                        &secret_refs,
                        outcome_now,
                    )?;
                    self.record_delivery_error(
                        connection_id,
                        "retryable_delivery_error",
                        &secret_refs,
                        Some(entry.reply_address.channel_id.clone()),
                        outcome_now,
                    );
                    updated
                }
                SlackDeliveryResult::Ambiguous { message } => {
                    let updated = self.outbox.mark_ambiguous(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secret_refs,
                        outcome_now,
                    )?;
                    self.record_delivery_error(
                        connection_id,
                        "ambiguous",
                        &secret_refs,
                        Some(entry.reply_address.channel_id.clone()),
                        outcome_now,
                    );
                    updated
                }
                SlackDeliveryResult::PermanentError { code, message } => {
                    let updated = self.outbox.mark_permanent_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secret_refs,
                        outcome_now,
                    )?;
                    self.record_delivery_error(
                        connection_id,
                        &code,
                        &secret_refs,
                        Some(entry.reply_address.channel_id.clone()),
                        outcome_now,
                    );
                    updated
                }
            };
            results.push(updated);
        }
        if let Some(now_ms) = last_now {
            self.maybe_prune_periodic(now_ms);
        }
        Ok(results)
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
            store.upsert(&stored.to_persisted())?;
        }
        Ok(())
    }

    fn connection_secret_values(&self, connection_id: &str) -> Vec<String> {
        [
            app_token_secret_name(connection_id),
            bot_token_secret_name(connection_id),
            signing_secret_name(connection_id),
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
            last_error: stored.last_error.clone(),
            last_delivery_error: stored.last_delivery_error.clone(),
            lease,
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
