//! Identity authorization, channel scope enforcement, and bot-binding resolution for Slack.
//!
//! Enforces GOAT 2's `linked`-default authorization policy:
//! - [`SlackAuthMode::Linked`] (default): unlinked Slack users are denied with
//!   [`SlackAuthDenyReason::AccountNotLinked`]; linked users are capped by their per-link
//!   `runtime_mode_ceiling` (default `full-access`, clamped by the issuer's ceiling).
//! - [`SlackAuthMode::Workspace`]: unlinked Slack users are permitted only up to
//!   `unlinked_runtime_mode_ceiling` (default `approval-required`, raised per connection only by
//!   the person); linked users are capped by their per-link `runtime_mode_ceiling`.
//!
//! A request that names no mode asks for full access. No mode lifts the fences that hold in
//! every mode: person-only steps (secrets, sign-in, payment), the capability fence on unlinked
//! senders, and the once-only ledger for sends under the owner's name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    BotId, RuntimeMode, SLACK_BOT_BINDING_LIMIT, SlackAuthMode, SlackBotBinding, SlackChannelScope,
    SlackConnectionConfig,
};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::link_revocation::{self, CodeTable, LinkScope};

const LINK_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const LINK_CODE_LEN: usize = 12;

/// Input attributes evaluated by [`SlackAuthGuard::authorize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackAuthRequest<'a> {
    pub team_id: &'a str,
    pub channel_id: &'a str,
    pub slack_user_id: &'a str,
    /// Explicit DM flag derived from Slack's `channel_type === "im"` / `surface === "dm"`.
    pub is_direct_message: bool,
    pub requested_runtime_mode: Option<RuntimeMode>,
}

/// Persisted mapping between a Slack workspace user and a GOAT account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedSlackUser {
    pub connection_id: String,
    pub team_id: String,
    pub slack_user_id: String,
    pub goat_account_id: String,
    pub runtime_mode_ceiling: RuntimeMode,
    pub linked_at_ms: u64,
}

/// One-time DM account-linking code issued to a GOAT user.
///
/// Only the SHA-256 hash of the normalized uppercase code is persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedLinkCode {
    pub code: String,
    pub runtime_mode_ceiling: RuntimeMode,
    pub expires_at_ms: u64,
}

/// Outcome of attempting to redeem a one-time DM `link <CODE>` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedeemLinkOutcome {
    Linked { goat_account_id: String },
    InvalidOrExpired,
}

/// Reason an inbound Slack message was denied by [`SlackAuthGuard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackAuthDenyReason {
    ConnectionDisabled,
    WorkspaceNotVerified,
    WorkspaceMismatch { expected: String, actual: String },
    EmptyChannelId,
    EmptyUserId,
    ChannelNotAllowed { channel_id: String },
    AccountNotLinked,
}

/// Authorization outcome for an inbound Slack message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackAuthDecision {
    Allowed {
        goat_account_id: Option<String>,
        linked: bool,
        effective_runtime_mode: RuntimeMode,
        bound_bot_id: Option<BotId>,
    },
    Denied {
        reason: SlackAuthDenyReason,
    },
}

/// Validation failure when configuring channel-to-bot bindings.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlackBotBindingError {
    #[error("too many slack bot bindings: {count} exceeds limit {limit}")]
    LimitExceeded { count: usize, limit: usize },
    #[error("slack bot binding has empty channel_id")]
    EmptyChannelId,
    #[error("slack bot binding for channel {channel_id} has empty bot_id")]
    EmptyBotId { channel_id: String },
    #[error("duplicate slack bot binding for channel {channel_id}")]
    DuplicateChannel { channel_id: String },
}

#[derive(Debug, thiserror::Error)]
pub enum SlackAuthStoreError {
    #[error("invalid identity link field: {0}")]
    InvalidInput(String),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

pub(crate) fn canonical_slack_channel_id(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

pub(crate) fn canonicalize_slack_channel_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in ids {
        let id = canonical_slack_channel_id(&raw);
        if !id.is_empty() && seen.insert(id.clone()) {
            out.push(id);
        }
    }
    out
}

pub(crate) fn canonicalize_slack_bot_bindings(
    bindings: Vec<SlackBotBinding>,
) -> Vec<SlackBotBinding> {
    bindings
        .into_iter()
        .map(|mut binding| {
            binding.channel_id = canonical_slack_channel_id(&binding.channel_id);
            binding
        })
        .collect()
}

/// Canonicalizes persisted bindings and removes only exact duplicates (same canonical channel
/// and same bot). Rows that conflict on the bot stay visible so the user can resolve them.
pub(crate) fn canonicalize_persisted_slack_bot_bindings(
    bindings: Vec<SlackBotBinding>,
) -> Vec<SlackBotBinding> {
    let mut seen_exact = BTreeSet::new();
    let mut out = Vec::new();
    for binding in canonicalize_slack_bot_bindings(bindings) {
        let key = (
            binding.channel_id.clone(),
            binding.bot_id.as_str().to_owned(),
        );
        if seen_exact.insert(key) {
            out.push(binding);
        }
    }
    out
}

/// Canonical channel IDs whose persisted bindings assign more than one distinct bot.
pub(crate) fn conflicting_slack_binding_channels(bindings: &[SlackBotBinding]) -> Vec<String> {
    let mut bots_by_channel: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for binding in bindings {
        let channel = canonical_slack_channel_id(&binding.channel_id);
        if channel.is_empty() {
            continue;
        }
        bots_by_channel
            .entry(channel)
            .or_default()
            .insert(binding.bot_id.as_str().trim().to_owned());
    }
    bots_by_channel
        .into_iter()
        .filter_map(|(channel, bots)| (bots.len() > 1).then_some(channel))
        .collect()
}

/// Validates channel-to-bot bindings (limit <= 100, non-empty IDs, unique canonical `channel_id`).
pub fn validate_bot_bindings(bindings: &[SlackBotBinding]) -> Result<(), SlackBotBindingError> {
    if bindings.len() > SLACK_BOT_BINDING_LIMIT {
        return Err(SlackBotBindingError::LimitExceeded {
            count: bindings.len(),
            limit: SLACK_BOT_BINDING_LIMIT,
        });
    }
    let mut seen_channels = BTreeSet::new();
    for binding in bindings {
        let channel = canonical_slack_channel_id(&binding.channel_id);
        if channel.is_empty() {
            return Err(SlackBotBindingError::EmptyChannelId);
        }
        if binding.bot_id.as_str().trim().is_empty() {
            return Err(SlackBotBindingError::EmptyBotId {
                channel_id: channel.clone(),
            });
        }
        if !seen_channels.insert(channel.clone()) {
            return Err(SlackBotBindingError::DuplicateChannel {
                channel_id: channel,
            });
        }
    }
    Ok(())
}

/// Resolves the GOAT bot bound to `channel_id`, if any.
pub fn resolve_bot_binding(bindings: &[SlackBotBinding], channel_id: &str) -> Option<BotId> {
    let channel_id = canonical_slack_channel_id(channel_id);
    bindings
        .iter()
        .find(|b| b.channel_id.trim() == channel_id)
        .or_else(|| {
            bindings
                .iter()
                .find(|b| canonical_slack_channel_id(&b.channel_id) == channel_id)
        })
        .map(|b| b.bot_id.clone())
}

/// Clamps `requested` to be no more permissive than `ceiling`. Unknown modes fail closed to
/// [`RuntimeMode::ApprovalRequired`].
pub fn cap_runtime_mode(requested: &RuntimeMode, ceiling: &RuntimeMode) -> RuntimeMode {
    let Some(req_rank) = runtime_mode_rank(requested) else {
        return RuntimeMode::ApprovalRequired;
    };
    let Some(ceil_rank) = runtime_mode_rank(ceiling) else {
        return RuntimeMode::ApprovalRequired;
    };
    if req_rank <= ceil_rank {
        requested.clone()
    } else {
        ceiling.clone()
    }
}

fn runtime_mode_rank(mode: &RuntimeMode) -> Option<u8> {
    match mode {
        RuntimeMode::ApprovalRequired => Some(0),
        RuntimeMode::AutoAcceptEdits => Some(1),
        RuntimeMode::Auto => Some(2),
        RuntimeMode::FullAccess => Some(3),
        RuntimeMode::Unknown(_) => None,
    }
}

/// Authorizes inbound Slack events against a persistent `(connection_id, team_id, slack_user_id) -> goat_account_id`
/// link registry and the connection's access policy.
pub struct SlackAuthGuard {
    conn: Mutex<Connection>,
    writes_since_maintenance: AtomicU64,
}

impl SlackAuthGuard {
    /// Opens a durable SQLite-backed identity link registry at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SlackAuthStoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        super::configure_sqlite_connection(&conn, true)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    /// Opens an in-memory identity link registry for tests.
    pub fn open_in_memory() -> Result<Self, SlackAuthStoreError> {
        let conn = Connection::open_in_memory()?;
        super::configure_sqlite_connection(&conn, false)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            writes_since_maintenance: AtomicU64::new(0),
        })
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls concurrent auth/link operations on `SQLITE_BUSY`.
    pub fn maintain(&self, truncate: bool) {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    fn maybe_maintain_locked(&self, conn: &Connection, now_ms: Option<u64>) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= super::SLACK_MAINTENANCE_WRITE_INTERVAL {
            if let Some(now_ms) = now_ms {
                let _ = conn.execute(
                    "DELETE FROM slack_link_codes WHERE expires_at_ms <= ?1 OR consumed_at_ms IS NOT NULL",
                    params![now_ms.min(i64::MAX as u64) as i64],
                );
            }
            super::maintain_sqlite(conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    /// Links `(connection_id, team_id, slack_user_id)` to `goat_account_id` with the default
    /// runtime mode ceiling (`full-access`). False when the owner unlinked this person a moment
    /// ago ([crate::link_revocation]): nothing is linked then.
    pub fn link_user(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
        goat_account_id: &str,
        linked_at_ms: u64,
    ) -> Result<bool, SlackAuthStoreError> {
        self.link_user_with_ceiling(
            connection_id,
            team_id,
            slack_user_id,
            goat_account_id,
            RuntimeMode::FullAccess,
            linked_at_ms,
        )
    }

    /// Links `(connection_id, team_id, slack_user_id)` to `goat_account_id` with an explicit
    /// per-link runtime mode ceiling (unknown modes fail closed to `approval-required`). Returns
    /// what [Self::link_user] returns.
    pub fn link_user_with_ceiling(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
        goat_account_id: &str,
        runtime_mode_ceiling: RuntimeMode,
        linked_at_ms: u64,
    ) -> Result<bool, SlackAuthStoreError> {
        let connection_id = connection_id.trim();
        let team_id = team_id.trim();
        let slack_user_id = slack_user_id.trim();
        let goat_account_id = goat_account_id.trim();
        if connection_id.is_empty()
            || team_id.is_empty()
            || slack_user_id.is_empty()
            || goat_account_id.is_empty()
        {
            return Err(SlackAuthStoreError::InvalidInput(
                "connection_id, team_id, slack_user_id, and goat_account_id must be non-empty"
                    .into(),
            ));
        }
        let ceiling_str = runtime_mode_to_storage(&runtime_mode_ceiling);
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let who = LinkScope {
            connection_id,
            scope_id: team_id,
            external_user_id: slack_user_id,
        };
        if link_revocation::refuses_link(&conn, who, linked_at_ms)? {
            return Ok(false);
        }
        conn.execute(
            "INSERT OR REPLACE INTO slack_user_links
                (connection_id, team_id, slack_user_id, goat_account_id, runtime_mode_ceiling, linked_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                connection_id,
                team_id,
                slack_user_id,
                goat_account_id,
                ceiling_str,
                linked_at_ms.min(i64::MAX as u64) as i64
            ],
        )?;
        self.maybe_maintain_locked(&conn, Some(linked_at_ms));
        Ok(true)
    }

    /// Removes an existing identity link and refuses new ones for this person for a while
    /// ([crate::link_revocation]). Returns `true` if a row was removed.
    pub fn unlink_user(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
        now_ms: u64,
    ) -> Result<bool, SlackAuthStoreError> {
        let who = LinkScope {
            connection_id: connection_id.trim(),
            scope_id: team_id.trim(),
            external_user_id: slack_user_id.trim(),
        };
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute(
            "DELETE FROM slack_user_links
             WHERE connection_id = ?1 AND team_id = ?2 AND slack_user_id = ?3",
            params![who.connection_id, who.scope_id, who.external_user_id],
        )?;
        link_revocation::revoke(&tx, CodeTable::Slack, who, now_ms)?;
        tx.commit()?;
        if removed > 0 {
            self.maybe_maintain_locked(&conn, None);
        }
        Ok(removed > 0)
    }

    /// Removes the links and one-time link codes of a connection that goes away. Its people were not
    /// unlinked one by one, so no marker is written ([crate::link_revocation]).
    pub fn delete_links_for_connection(
        &self,
        connection_id: &str,
    ) -> Result<(), SlackAuthStoreError> {
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for table in ["slack_user_links", "slack_link_codes"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE connection_id = ?1"),
                params![connection_id.trim()],
            )?;
        }
        tx.commit()?;
        self.maybe_maintain_locked(&conn, None);
        Ok(())
    }

    /// Looks up the GOAT account linked to `(connection_id, team_id, slack_user_id)`.
    pub fn lookup_linked_account(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
    ) -> Result<Option<String>, SlackAuthStoreError> {
        Ok(self
            .lookup_linked_identity(connection_id, team_id, slack_user_id)?
            .map(|(account_id, _)| account_id))
    }

    fn lookup_linked_identity(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
    ) -> Result<Option<(String, RuntimeMode)>, SlackAuthStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let row = conn
            .query_row(
                "SELECT goat_account_id, runtime_mode_ceiling FROM slack_user_links
                 WHERE connection_id = ?1 AND team_id = ?2 AND slack_user_id = ?3",
                params![connection_id.trim(), team_id.trim(), slack_user_id.trim()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(row.map(|(account, ceiling)| (account, runtime_mode_from_storage(&ceiling))))
    }

    /// Lists all linked Slack users for `connection_id`.
    pub fn list_linked_users(
        &self,
        connection_id: &str,
    ) -> Result<Vec<LinkedSlackUser>, SlackAuthStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare(
            "SELECT connection_id, team_id, slack_user_id, goat_account_id, runtime_mode_ceiling, linked_at_ms
             FROM slack_user_links
             WHERE connection_id = ?1
             ORDER BY linked_at_ms ASC, slack_user_id ASC",
        )?;
        let mut rows = stmt.query(params![connection_id.trim()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let ceiling_raw: String = row.get(4)?;
            let linked_at: i64 = row.get(5)?;
            out.push(LinkedSlackUser {
                connection_id: row.get(0)?,
                team_id: row.get(1)?,
                slack_user_id: row.get(2)?,
                goat_account_id: row.get(3)?,
                runtime_mode_ceiling: runtime_mode_from_storage(&ceiling_raw),
                linked_at_ms: linked_at.max(0) as u64,
            });
        }
        Ok(out)
    }

    /// Issues a single-use DM link code for `(connection_id, goat_account_id)` with the default
    /// ceiling (`full-access`): the owner's own Slack account runs as the owner does in the app.
    pub fn issue_link_code(
        &self,
        connection_id: &str,
        goat_account_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedLinkCode, SlackAuthStoreError> {
        self.issue_link_code_with_ceiling(
            connection_id,
            goat_account_id,
            RuntimeMode::FullAccess,
            RuntimeMode::FullAccess,
            now_ms,
            ttl_ms,
        )
    }

    /// Issues a single-use DM link code carrying a runtime mode ceiling clamped by
    /// `issuer_ceiling` (matching GOAT 1's per-code ceiling semantics).
    ///
    /// Stores only the SHA-256 hash of the normalized uppercase code in `slack_link_codes` and
    /// prunes expired or already-consumed codes.
    pub fn issue_link_code_with_ceiling(
        &self,
        connection_id: &str,
        goat_account_id: &str,
        requested_ceiling: RuntimeMode,
        issuer_ceiling: RuntimeMode,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedLinkCode, SlackAuthStoreError> {
        let connection_id = connection_id.trim();
        let goat_account_id = goat_account_id.trim();
        if connection_id.is_empty() || goat_account_id.is_empty() {
            return Err(SlackAuthStoreError::InvalidInput(
                "connection_id and goat_account_id must be non-empty".into(),
            ));
        }
        if ttl_ms == 0 {
            return Err(SlackAuthStoreError::InvalidInput(
                "link code ttl_ms must be > 0".into(),
            ));
        }

        let effective_ceiling = cap_runtime_mode(&requested_ceiling, &issuer_ceiling);
        let ceiling_str = runtime_mode_to_storage(&effective_ceiling);
        let code = generate_link_code();
        let code_hash = hash_link_code(&code);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let now_i64 = now_ms.min(i64::MAX as u64) as i64;

        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = conn.execute(
            "DELETE FROM slack_link_codes WHERE expires_at_ms <= ?1 OR consumed_at_ms IS NOT NULL",
            params![now_i64],
        )?;
        conn.execute(
            "INSERT INTO slack_link_codes (
                code_hash, connection_id, goat_account_id, runtime_mode_ceiling,
                created_at_ms, expires_at_ms, consumed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![
                code_hash,
                connection_id,
                goat_account_id,
                ceiling_str,
                now_i64,
                expires_at_ms.min(i64::MAX as u64) as i64,
            ],
        )?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(IssuedLinkCode {
            code,
            runtime_mode_ceiling: effective_ceiling,
            expires_at_ms,
        })
    }

    /// Deletes expired or consumed rows from `slack_link_codes` and returns the count removed.
    pub fn prune_expired_link_codes(&self, now_ms: u64) -> Result<usize, SlackAuthStoreError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let removed = conn.execute(
            "DELETE FROM slack_link_codes WHERE expires_at_ms <= ?1 OR consumed_at_ms IS NOT NULL",
            params![now_ms.min(i64::MAX as u64) as i64],
        )?;
        if removed > 0 {
            super::maintain_sqlite(&conn, super::SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
        Ok(removed)
    }

    /// Atomically redeems a one-time DM link code in an `IMMEDIATE` SQLite transaction.
    ///
    /// Verifies the SHA-256 hash matches an unconsumed, unexpired code for `connection_id`, marks
    /// it consumed, and links `(connection_id, team_id, slack_user_id)` to the issued
    /// `goat_account_id` with the code's persisted runtime mode ceiling. A person unlinked a
    /// moment ago is refused without using up the code.
    pub fn redeem_link_code(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
        code: &str,
        now_ms: u64,
    ) -> Result<RedeemLinkOutcome, SlackAuthStoreError> {
        let connection_id = connection_id.trim();
        let team_id = team_id.trim();
        let slack_user_id = slack_user_id.trim();
        if connection_id.is_empty() || team_id.is_empty() || slack_user_id.is_empty() {
            return Err(SlackAuthStoreError::InvalidInput(
                "connection_id, team_id, and slack_user_id must be non-empty".into(),
            ));
        }
        let trimmed_code = code.trim();
        if trimmed_code.is_empty() {
            return Ok(RedeemLinkOutcome::InvalidOrExpired);
        }

        let code_hash = hash_link_code(trimmed_code);
        let now_i64 = now_ms.min(i64::MAX as u64) as i64;

        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let who = LinkScope {
            connection_id,
            scope_id: team_id,
            external_user_id: slack_user_id,
        };
        if link_revocation::revoked_until(&tx, who, now_ms)?.is_some() {
            return Ok(RedeemLinkOutcome::InvalidOrExpired);
        }
        let row: Option<(String, String, i64, Option<i64>)> = tx
            .query_row(
                "SELECT goat_account_id, runtime_mode_ceiling, expires_at_ms, consumed_at_ms
                 FROM slack_link_codes
                 WHERE code_hash = ?1 AND connection_id = ?2",
                params![code_hash, connection_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;

        let Some((goat_account_id, ceiling_raw, expires_at_ms, consumed_at_ms)) = row else {
            return Ok(RedeemLinkOutcome::InvalidOrExpired);
        };
        if consumed_at_ms.is_some() || now_i64 >= expires_at_ms {
            return Ok(RedeemLinkOutcome::InvalidOrExpired);
        }

        let updated = tx.execute(
            "UPDATE slack_link_codes
             SET consumed_at_ms = ?1
             WHERE code_hash = ?2 AND connection_id = ?3 AND consumed_at_ms IS NULL",
            params![now_i64, code_hash, connection_id],
        )?;
        if updated != 1 {
            return Ok(RedeemLinkOutcome::InvalidOrExpired);
        }

        let ceiling = runtime_mode_from_storage(&ceiling_raw);
        let ceiling_str = runtime_mode_to_storage(&ceiling);
        tx.execute(
            "INSERT OR REPLACE INTO slack_user_links
                (connection_id, team_id, slack_user_id, goat_account_id, runtime_mode_ceiling, linked_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                connection_id,
                team_id,
                slack_user_id,
                goat_account_id,
                ceiling_str,
                now_i64,
            ],
        )?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn, Some(now_ms));
        Ok(RedeemLinkOutcome::Linked { goat_account_id })
    }

    /// Evaluates channel scope, workspace identity, user linking policy, runtime mode ceiling,
    /// and bot binding for an inbound Slack message.
    pub fn authorize(
        &self,
        config: &SlackConnectionConfig,
        req: &SlackAuthRequest<'_>,
    ) -> Result<SlackAuthDecision, SlackAuthStoreError> {
        if !config.enabled {
            return Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::ConnectionDisabled,
            });
        }
        let team_id = req.team_id.trim();
        let channel_id = req.channel_id.trim();
        let slack_user_id = req.slack_user_id.trim();

        if channel_id.is_empty() {
            return Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::EmptyChannelId,
            });
        }
        if slack_user_id.is_empty() {
            return Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::EmptyUserId,
            });
        }
        let Some(expected_team) = config
            .team_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::WorkspaceNotVerified,
            });
        };
        if team_id.is_empty() || expected_team != team_id {
            return Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::WorkspaceMismatch {
                    expected: expected_team.to_owned(),
                    actual: team_id.to_owned(),
                },
            });
        }

        let canonical_channel_id = canonical_slack_channel_id(channel_id);
        if !req.is_direct_message
            && config.channel_scope == SlackChannelScope::Listed
            && !config
                .allowed_channel_ids
                .iter()
                .any(|allowed| canonical_slack_channel_id(allowed) == canonical_channel_id)
        {
            return Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::ChannelNotAllowed {
                    channel_id: channel_id.to_owned(),
                },
            });
        }

        let linked_identity =
            self.lookup_linked_identity(&config.connection_id, team_id, slack_user_id)?;
        let requested = req
            .requested_runtime_mode
            .clone()
            .unwrap_or(RuntimeMode::FullAccess);
        let bound_bot_id = resolve_bot_binding(&config.bot_bindings, channel_id);

        match (config.auth_mode, linked_identity) {
            (_, Some((account_id, linked_ceiling))) => Ok(SlackAuthDecision::Allowed {
                goat_account_id: Some(account_id),
                linked: true,
                effective_runtime_mode: cap_runtime_mode(&requested, &linked_ceiling),
                bound_bot_id,
            }),
            (SlackAuthMode::Linked, None) => Ok(SlackAuthDecision::Denied {
                reason: SlackAuthDenyReason::AccountNotLinked,
            }),
            (SlackAuthMode::Workspace, None) => Ok(SlackAuthDecision::Allowed {
                goat_account_id: None,
                linked: false,
                effective_runtime_mode: cap_runtime_mode(
                    &requested,
                    &config.unlinked_runtime_mode_ceiling,
                ),
                bound_bot_id,
            }),
        }
    }
}

fn runtime_mode_to_storage(mode: &RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
        RuntimeMode::Unknown(_) => "approval-required",
    }
}

fn runtime_mode_from_storage(raw: &str) -> RuntimeMode {
    match raw.trim() {
        "approval-required" => RuntimeMode::ApprovalRequired,
        "auto-accept-edits" => RuntimeMode::AutoAcceptEdits,
        "auto" => RuntimeMode::Auto,
        "full-access" => RuntimeMode::FullAccess,
        _ => RuntimeMode::ApprovalRequired,
    }
}

fn generate_link_code() -> String {
    let mut rng = rand::rng();
    let mut out = String::with_capacity(LINK_CODE_LEN);
    for _ in 0..LINK_CODE_LEN {
        let idx = rng.random_range(0..LINK_CODE_ALPHABET.len());
        out.push(LINK_CODE_ALPHABET[idx] as char);
    }
    out
}

fn hash_link_code(code: &str) -> String {
    let normalized = code.trim().to_ascii_uppercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_user_links (
            connection_id TEXT NOT NULL,
            team_id TEXT NOT NULL,
            slack_user_id TEXT NOT NULL,
            goat_account_id TEXT NOT NULL,
            runtime_mode_ceiling TEXT NOT NULL DEFAULT 'full-access',
            linked_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, team_id, slack_user_id)
        );
        CREATE TABLE IF NOT EXISTS slack_link_codes (
            code_hash TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            goat_account_id TEXT NOT NULL,
            runtime_mode_ceiling TEXT NOT NULL DEFAULT 'full-access',
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            consumed_at_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_slack_link_codes_conn
            ON slack_link_codes (connection_id, expires_at_ms);",
    )?;
    ensure_column(
        conn,
        "slack_user_links",
        "runtime_mode_ceiling",
        "TEXT NOT NULL DEFAULT 'full-access'",
    )?;
    ensure_column(
        conn,
        "slack_link_codes",
        "runtime_mode_ceiling",
        "TEXT NOT NULL DEFAULT 'full-access'",
    )?;
    link_revocation::init_schema(conn)?;
    promote_default_link_ceilings(conn)
}

/// Marker of [promote_default_link_ceilings] in `slack_auth_migrations`.
const FULL_ACCESS_LINKS_MIGRATION: &str = "default-link-ceiling-full-access";

/// Once per registry: links and unredeemed codes written while the default ceiling was
/// `approval-required` move to the new default, `full-access`. No such row holds a person's own
/// choice: until this change the only product issuer (`slack_runtime` `IssueLinkCode`, the
/// settings and phone `issue_link_code` op) called [SlackAuthGuard::issue_link_code] with the
/// default, and the explicit-ceiling calls ([SlackAuthGuard::issue_link_code_with_ceiling],
/// [SlackAuthGuard::link_user_with_ceiling]) never had a caller outside tests. A ceiling lowered
/// after this ran is never raised again.
fn promote_default_link_ceilings(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_auth_migrations (name TEXT PRIMARY KEY NOT NULL);",
    )?;
    let tx = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let first_run = tx.execute(
        "INSERT OR IGNORE INTO slack_auth_migrations (name) VALUES (?1)",
        params![FULL_ACCESS_LINKS_MIGRATION],
    )? == 1;
    if first_run {
        tx.execute(
            "UPDATE slack_user_links SET runtime_mode_ceiling = 'full-access'
             WHERE runtime_mode_ceiling = 'approval-required'",
            [],
        )?;
        tx.execute(
            "UPDATE slack_link_codes SET runtime_mode_ceiling = 'full-access'
             WHERE runtime_mode_ceiling = 'approval-required' AND consumed_at_ms IS NULL",
            [],
        )?;
    }
    tx.commit()
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(());
        }
    }
    conn.execute(
        &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
        [],
    )?;
    Ok(())
}
