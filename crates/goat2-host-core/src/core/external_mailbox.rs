//! Durable SQLite store for external MCP bidirectional session mailboxes
//! (`<data_dir>/external_mailboxes.sqlite`).
//!
//! Each external MCP session registers its own server-minted `peerId` (`ext:<tokenId>:<rand16hex>`)
//! and 256-bit `mailboxToken` (stored ONLY as a 32-byte SHA-256 hash and verified in constant time).
//! This cleanly isolates dozens of concurrent sessions/subagents sharing a single MCP bearer token,
//! survives `goat2-host` restarts, enforces strict per-token/global/per-mailbox/waiter caps, and
//! gives GOAT 2 threads a server-authorized `mailbox.send` return path.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::api::{
    ErrorCode, MailboxCloseResult, MailboxMessage, MailboxMessageKind, MailboxReadResult,
    MailboxRegisterResult, MailboxSendResult, MailboxWaitResult, SurfaceError,
};

pub const MAILBOX_DB_FILENAME: &str = "external_mailboxes.sqlite";

pub const MAILBOX_TTL_MIN_SEC: u64 = 60;
pub const MAILBOX_TTL_DEFAULT_SEC: u64 = 86_400;
pub const MAILBOX_TTL_MAX_SEC: u64 = 604_800;

pub const MAILBOX_MAX_PER_TOKEN: usize = 64;
pub const MAILBOX_MAX_GLOBAL: usize = 512;
pub const MAILBOX_MAX_MESSAGES: usize = 200;
pub const MAILBOX_MAX_BYTES: usize = 1024 * 1024;
pub const MAILBOX_MAX_MESSAGE_BYTES: usize = 64 * 1024;

pub const MAILBOX_MAX_LABEL_CHARS: usize = 64;
pub const MAILBOX_MAX_SESSION_HINT_CHARS: usize = 128;
pub const MAILBOX_MAX_CLIENT_REQUEST_ID_CHARS: usize = 128;

pub const MAILBOX_READ_DEFAULT_LIMIT: u32 = 20;
pub const MAILBOX_READ_MAX_LIMIT: u32 = 50;

pub const MAILBOX_WAIT_DEFAULT_MS: u64 = 20_000;
pub const MAILBOX_WAIT_MAX_MS: u64 = 25_000;
pub const MAILBOX_MAX_GLOBAL_WAITERS: usize = 64;

/// Response byte packing cap for `mailbox.read` / `mailbox.wait` so pages stay safely beneath
/// Antigravity's 8 KiB MCP result budget while always returning at least 1 message if available.
pub const MAILBOX_PAGE_MAX_BYTES: usize = 6 * 1024;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS external_mailboxes (
    peer_id TEXT PRIMARY KEY,
    token_id TEXT NOT NULL,
    mailbox_token_hash BLOB NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    session_hint TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    oldest_retained_seq INTEGER NOT NULL DEFAULT 1,
    next_seq INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_ext_mb_token ON external_mailboxes(token_id);
CREATE INDEX IF NOT EXISTS idx_ext_mb_exp ON external_mailboxes(expires_at_ms);

CREATE TABLE IF NOT EXISTS external_mailbox_messages (
    peer_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    from_thread_id TEXT NOT NULL,
    from_host TEXT NOT NULL DEFAULT 'local',
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    payload_bytes INTEGER NOT NULL,
    in_reply_to_input_id TEXT,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (peer_id, seq),
    FOREIGN KEY (peer_id) REFERENCES external_mailboxes(peer_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS external_mailbox_reply_grants (
    target_thread_id TEXT NOT NULL,
    peer_id TEXT NOT NULL,
    granted_at_ms INTEGER NOT NULL,
    PRIMARY KEY (target_thread_id, peer_id),
    FOREIGN KEY (peer_id) REFERENCES external_mailboxes(peer_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS external_mailbox_idempotency (
    from_thread_id TEXT NOT NULL,
    peer_id TEXT NOT NULL,
    client_request_id TEXT NOT NULL,
    payload_hash BLOB NOT NULL,
    seq INTEGER NOT NULL,
    delivered_at_ms INTEGER NOT NULL,
    PRIMARY KEY (from_thread_id, peer_id, client_request_id),
    FOREIGN KEY (peer_id) REFERENCES external_mailboxes(peer_id) ON DELETE CASCADE
);
"#;

#[derive(Debug)]
pub enum MailboxError {
    InvalidParams(String),
    PermissionDenied(String),
    NotFound(String),
    IdempotencyMismatch(String),
    ResourceExhausted(String),
    WaiterConflict(String),
    Internal(String),
}

impl MailboxError {
    pub fn into_surface_error(self) -> SurfaceError {
        match self {
            Self::InvalidParams(msg) => {
                SurfaceError::new(ErrorCode::InvalidRequest, "invalid_params", msg, false)
            }
            Self::PermissionDenied(msg) => {
                SurfaceError::new(ErrorCode::PermissionDenied, "permission_denied", msg, false)
            }
            Self::NotFound(msg) => SurfaceError::new(ErrorCode::NotFound, "not_found", msg, false),
            Self::IdempotencyMismatch(msg) => {
                SurfaceError::new(ErrorCode::Conflict, "idempotency_mismatch", msg, false)
            }
            Self::ResourceExhausted(msg) => {
                SurfaceError::new(ErrorCode::ResourceExhausted, "mailbox_limit", msg, true)
            }
            Self::WaiterConflict(msg) => {
                SurfaceError::new(ErrorCode::Conflict, "waiter_conflict", msg, true)
            }
            Self::Internal(msg) => {
                SurfaceError::new(ErrorCode::Internal, "internal_error", msg, true)
            }
        }
    }
}

#[derive(Default)]
struct WaiterState {
    active: HashSet<String>,
    notifiers: HashMap<String, Arc<Notify>>,
}

struct WaiterGuard {
    state: Arc<Mutex<WaiterState>>,
    peer_id: String,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.active.remove(&self.peer_id);
        if let Some(n) = guard.notifiers.get(&self.peer_id)
            && Arc::strong_count(n) <= 1
        {
            guard.notifiers.remove(&self.peer_id);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedPeerMeta {
    pub peer_id: String,
    pub token_id: String,
    pub label: String,
    pub expires_at_ms: i64,
}

#[derive(Clone)]
pub struct ExternalMailboxStore {
    conn: Arc<Mutex<Connection>>,
    waiters: Arc<Mutex<WaiterState>>,
}

impl std::fmt::Debug for ExternalMailboxStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalMailboxStore")
            .finish_non_exhaustive()
    }
}

impl ExternalMailboxStore {
    /// Open or create `<data_dir>/external_mailboxes.sqlite` with WAL, foreign keys, and `0o600`
    /// permissions on Unix.
    pub fn open(path: &Path) -> Result<Self, MailboxError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| MailboxError::Internal(format!("create mailbox dir: {e}")))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| MailboxError::Internal(format!("open mailbox db: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Self::init_connection(conn)
    }

    /// Open an in-memory SQLite mailbox store (for unit tests without filesystem overhead).
    pub fn open_in_memory() -> Result<Self, MailboxError> {
        let conn = Connection::open_in_memory()
            .map_err(|e| MailboxError::Internal(format!("open in-memory mailbox db: {e}")))?;
        Self::init_connection(conn)
    }

    fn init_connection(conn: Connection) -> Result<Self, MailboxError> {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| MailboxError::Internal(format!("mailbox WAL pragma: {e}")))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| MailboxError::Internal(format!("mailbox sync pragma: {e}")))?;
        conn.pragma_update(None, "busy_timeout", 5000_i64)
            .map_err(|e| MailboxError::Internal(format!("mailbox busy_timeout: {e}")))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| MailboxError::Internal(format!("mailbox foreign_keys: {e}")))?;
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|e| MailboxError::Internal(format!("mailbox schema init: {e}")))?;
        conn.pragma_update(None, "user_version", 1_i64)
            .map_err(|e| MailboxError::Internal(format!("mailbox user_version: {e}")))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            waiters: Arc::new(Mutex::new(WaiterState::default())),
        })
    }

    /// Register a new capability-bound mailbox owned by `token_id`.
    pub fn register(
        &self,
        token_id: &str,
        label: Option<&str>,
        session_hint: Option<&str>,
        ttl_sec: Option<u64>,
        now_ms: i64,
    ) -> Result<MailboxRegisterResult, MailboxError> {
        let token_id = token_id.trim();
        if token_id.is_empty() || token_id.len() > 128 {
            return Err(MailboxError::InvalidParams("invalid token id".into()));
        }
        let clean_label = sanitize_short_field(label.unwrap_or(""), MAILBOX_MAX_LABEL_CHARS);
        let clean_hint =
            sanitize_short_field(session_hint.unwrap_or(""), MAILBOX_MAX_SESSION_HINT_CHARS);
        let ttl = ttl_sec.unwrap_or(MAILBOX_TTL_DEFAULT_SEC);
        if !(MAILBOX_TTL_MIN_SEC..=MAILBOX_TTL_MAX_SEC).contains(&ttl) {
            return Err(MailboxError::InvalidParams(format!(
                "ttlSec must be between {MAILBOX_TTL_MIN_SEC} and {MAILBOX_TTL_MAX_SEC}"
            )));
        }
        let expires_at_ms = now_ms.saturating_add((ttl as i64).saturating_mul(1000));

        let mut peer_rand = [0u8; 8];
        let mut secret_bytes = [0u8; 32];
        let rng = SystemRandom::new();
        rng.fill(&mut peer_rand)
            .map_err(|_| MailboxError::Internal("system csprng failure".into()))?;
        rng.fill(&mut secret_bytes)
            .map_err(|_| MailboxError::Internal("system csprng failure".into()))?;
        let peer_id = format!("ext:{token_id}:{}", hex_lower(&peer_rand));
        let mailbox_token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret_bytes);
        let token_hash = sha256_bytes(mailbox_token.as_bytes());

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| MailboxError::Internal(format!("begin register tx: {e}")))?;

        evict_expired_tx(&tx, now_ms)?;

        let per_token: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM external_mailboxes WHERE token_id = ?1",
                params![token_id],
                |r| r.get(0),
            )
            .map_err(|e| MailboxError::Internal(format!("count per-token mailboxes: {e}")))?;
        if per_token as usize >= MAILBOX_MAX_PER_TOKEN {
            return Err(MailboxError::ResourceExhausted(format!(
                "client token reached the maximum of {MAILBOX_MAX_PER_TOKEN} active mailboxes; close unused mailboxes with mailbox.close"
            )));
        }

        let global_count: i64 = tx
            .query_row("SELECT COUNT(*) FROM external_mailboxes", [], |r| r.get(0))
            .map_err(|e| MailboxError::Internal(format!("count global mailboxes: {e}")))?;
        if global_count as usize >= MAILBOX_MAX_GLOBAL {
            return Err(MailboxError::ResourceExhausted(format!(
                "host reached the maximum of {MAILBOX_MAX_GLOBAL} active external mailboxes"
            )));
        }

        tx.execute(
            "INSERT INTO external_mailboxes (
                peer_id, token_id, mailbox_token_hash, label, session_hint,
                created_at_ms, expires_at_ms, oldest_retained_seq, next_seq, total_bytes
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 0, 0)",
            params![
                &peer_id,
                token_id,
                token_hash.as_slice(),
                &clean_label,
                &clean_hint,
                now_ms,
                expires_at_ms,
            ],
        )
        .map_err(|e| MailboxError::Internal(format!("insert mailbox: {e}")))?;

        tx.commit()
            .map_err(|e| MailboxError::Internal(format!("commit register tx: {e}")))?;

        Ok(MailboxRegisterResult {
            peer_id,
            mailbox_token,
            expires_at_ms,
        })
    }

    /// Validate that `peer_id` exists, is unexpired, and is owned by `token_id` (used by
    /// `thread.send { replyTo }` before admitting input).
    pub fn verify_peer_for_token(
        &self,
        token_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> Result<VerifiedPeerMeta, MailboxError> {
        let peer_id = peer_id.trim();
        if !is_valid_peer_id(peer_id) {
            return Err(MailboxError::InvalidParams(
                "replyTo must be a valid external mailbox peerId (ext:<tokenId>:<id>)".into(),
            ));
        }
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| MailboxError::Internal(format!("begin verify tx: {e}")))?;
        evict_expired_tx(&tx, now_ms)?;
        let row: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT token_id, label, expires_at_ms FROM external_mailboxes WHERE peer_id = ?1",
                params![peer_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| MailboxError::Internal(format!("lookup mailbox: {e}")))?;
        tx.commit()
            .map_err(|e| MailboxError::Internal(format!("commit verify tx: {e}")))?;

        let Some((owner_token, label, expires_at_ms)) = row else {
            return Err(MailboxError::NotFound(
                "external mailbox not found or expired".into(),
            ));
        };
        if owner_token != token_id {
            return Err(MailboxError::PermissionDenied(
                "replyTo mailbox belongs to another MCP client token".into(),
            ));
        }
        Ok(VerifiedPeerMeta {
            peer_id: peer_id.to_owned(),
            token_id: owner_token,
            label,
            expires_at_ms,
        })
    }

    /// Record a server-authoritative reply grant allowing `target_thread_id` to call
    /// `mailbox.send` to `peer_id`.
    pub fn grant_reply(
        &self,
        target_thread_id: &str,
        peer_id: &str,
        now_ms: i64,
    ) -> Result<(), MailboxError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM external_mailboxes WHERE peer_id = ?1 AND expires_at_ms > ?2",
                params![peer_id, now_ms],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| MailboxError::Internal(format!("check mailbox for grant: {e}")))?;
        if exists.is_none() {
            return Err(MailboxError::NotFound(
                "external mailbox not found or expired".into(),
            ));
        }
        conn.execute(
            "INSERT OR REPLACE INTO external_mailbox_reply_grants (target_thread_id, peer_id, granted_at_ms)
             VALUES (?1, ?2, ?3)",
            params![target_thread_id, peer_id, now_ms],
        )
        .map_err(|e| MailboxError::Internal(format!("insert reply grant: {e}")))?;
        Ok(())
    }

    /// Deliver a message into `peer_id`'s durable mailbox.
    ///
    /// When `require_grant_for_threads` is `Some(candidates)`, at least one thread id in
    /// `candidates` MUST hold a live row in `external_mailbox_reply_grants` for `peer_id`.
    /// When `None`, delivery is an internal host mirror (e.g., `RunFinished` auto-mirror after a
    /// validated `thread.send { replyTo }`).
    #[allow(clippy::too_many_arguments)]
    pub fn send(
        &self,
        peer_id: &str,
        from_thread_id: &str,
        from_host: &str,
        kind: MailboxMessageKind,
        text: &str,
        in_reply_to_input_id: Option<&str>,
        client_request_id: Option<&str>,
        require_grant_for_threads: Option<&[String]>,
        now_ms: i64,
    ) -> Result<MailboxSendResult, MailboxError> {
        let peer_id = peer_id.trim();
        if !is_valid_peer_id(peer_id) {
            return Err(MailboxError::InvalidParams(
                "peerId must be a valid external mailbox peerId".into(),
            ));
        }
        if text.is_empty() {
            return Err(MailboxError::InvalidParams("text must not be empty".into()));
        }
        if text.len() > MAILBOX_MAX_MESSAGE_BYTES {
            return Err(MailboxError::InvalidParams(format!(
                "text exceeds maximum size of {MAILBOX_MAX_MESSAGE_BYTES} bytes"
            )));
        }
        let clean_crid = match client_request_id {
            Some(raw) => {
                let t = raw.trim();
                if t.is_empty() || t.len() > MAILBOX_MAX_CLIENT_REQUEST_ID_CHARS {
                    return Err(MailboxError::InvalidParams(format!(
                        "clientRequestId must be 1..={MAILBOX_MAX_CLIENT_REQUEST_ID_CHARS} characters"
                    )));
                }
                Some(t)
            }
            None => None,
        };
        let payload_hash = hash_send_payload(kind, in_reply_to_input_id, text);
        let payload_bytes = text.len() as i64;

        let result = {
            let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| MailboxError::Internal(format!("begin send tx: {e}")))?;

            evict_expired_tx(&tx, now_ms)?;

            let mb_row: Option<(i64, i64, i64)> = tx
                .query_row(
                    "SELECT next_seq, oldest_retained_seq, total_bytes
                     FROM external_mailboxes
                     WHERE peer_id = ?1 AND expires_at_ms > ?2",
                    params![peer_id, now_ms],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| MailboxError::Internal(format!("load mailbox on send: {e}")))?;

            let Some((next_seq, mut oldest_retained_seq, mut total_bytes)) = mb_row else {
                return Err(MailboxError::NotFound(
                    "external mailbox not found or expired".into(),
                ));
            };

            if let Some(candidates) = require_grant_for_threads {
                let mut granted = false;
                for tid in candidates {
                    let hit: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM external_mailbox_reply_grants
                             WHERE target_thread_id = ?1 AND peer_id = ?2",
                            params![tid, peer_id],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(|e| MailboxError::Internal(format!("check reply grant: {e}")))?;
                    if hit.is_some() {
                        granted = true;
                        break;
                    }
                }
                if !granted {
                    return Err(MailboxError::PermissionDenied(
                        "this thread has no reply grant for the requested external mailbox".into(),
                    ));
                }
            }

            if let Some(crid) = clean_crid {
                let existing: Option<(Vec<u8>, i64, i64)> = tx
                    .query_row(
                        "SELECT payload_hash, seq, delivered_at_ms
                         FROM external_mailbox_idempotency
                         WHERE from_thread_id = ?1 AND peer_id = ?2 AND client_request_id = ?3",
                        params![from_thread_id, peer_id, crid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(|e| MailboxError::Internal(format!("lookup idempotency: {e}")))?;
                if let Some((stored_hash, seq, delivered_at_ms)) = existing {
                    if ct_eq_slice(&stored_hash, &payload_hash) {
                        tx.commit().map_err(|e| {
                            MailboxError::Internal(format!("commit dedup send tx: {e}"))
                        })?;
                        return Ok(MailboxSendResult {
                            peer_id: peer_id.to_owned(),
                            seq: seq.max(0) as u64,
                            delivered_at_ms,
                            deduplicated: true,
                        });
                    }
                    return Err(MailboxError::IdempotencyMismatch(
                        "clientRequestId was already used with a different mailbox message payload"
                            .into(),
                    ));
                }
            }

            let new_seq = next_seq.saturating_add(1);
            tx.execute(
                "INSERT INTO external_mailbox_messages (
                    peer_id, seq, from_thread_id, from_host, kind, text, payload_bytes,
                    in_reply_to_input_id, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    peer_id,
                    new_seq,
                    from_thread_id,
                    from_host,
                    kind.as_str(),
                    text,
                    payload_bytes,
                    in_reply_to_input_id,
                    now_ms,
                ],
            )
            .map_err(|e| MailboxError::Internal(format!("insert mailbox message: {e}")))?;
            total_bytes = total_bytes.saturating_add(payload_bytes);

            let mut msg_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM external_mailbox_messages WHERE peer_id = ?1",
                    params![peer_id],
                    |r| r.get(0),
                )
                .map_err(|e| MailboxError::Internal(format!("count mailbox messages: {e}")))?;

            while (msg_count as usize) > MAILBOX_MAX_MESSAGES
                || ((total_bytes as usize) > MAILBOX_MAX_BYTES && msg_count > 1)
            {
                let oldest: Option<(i64, i64)> = tx
                    .query_row(
                        "SELECT seq, payload_bytes FROM external_mailbox_messages
                         WHERE peer_id = ?1 ORDER BY seq ASC LIMIT 1",
                        params![peer_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| MailboxError::Internal(format!("select oldest msg: {e}")))?;
                let Some((evict_seq, evict_bytes)) = oldest else {
                    break;
                };
                tx.execute(
                    "DELETE FROM external_mailbox_messages WHERE peer_id = ?1 AND seq = ?2",
                    params![peer_id, evict_seq],
                )
                .map_err(|e| MailboxError::Internal(format!("evict oldest msg: {e}")))?;
                msg_count -= 1;
                total_bytes = total_bytes.saturating_sub(evict_bytes).max(0);
                let next_oldest = evict_seq.saturating_add(1);
                if next_oldest > oldest_retained_seq {
                    oldest_retained_seq = next_oldest;
                }
            }

            tx.execute(
                "UPDATE external_mailboxes
                 SET next_seq = ?1, oldest_retained_seq = ?2, total_bytes = ?3
                 WHERE peer_id = ?4",
                params![new_seq, oldest_retained_seq, total_bytes, peer_id],
            )
            .map_err(|e| MailboxError::Internal(format!("update mailbox counters: {e}")))?;

            if let Some(crid) = clean_crid {
                tx.execute(
                    "INSERT INTO external_mailbox_idempotency (
                        from_thread_id, peer_id, client_request_id, payload_hash, seq, delivered_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        from_thread_id,
                        peer_id,
                        crid,
                        payload_hash.as_slice(),
                        new_seq,
                        now_ms,
                    ],
                )
                .map_err(|e| MailboxError::Internal(format!("insert idempotency: {e}")))?;
            }

            tx.commit()
                .map_err(|e| MailboxError::Internal(format!("commit send tx: {e}")))?;

            MailboxSendResult {
                peer_id: peer_id.to_owned(),
                seq: new_seq.max(0) as u64,
                delivered_at_ms: now_ms,
                deduplicated: false,
            }
        };

        self.notify_peer(peer_id);
        Ok(result)
    }

    /// Non-destructive cursor read (`mailbox.read`) requiring matching `token_id` + `mailbox_token`.
    #[allow(clippy::too_many_arguments)]
    pub fn read(
        &self,
        token_id: &str,
        peer_id: &str,
        mailbox_token: &str,
        after_seq: u64,
        limit: Option<u32>,
        max_page_bytes: usize,
        now_ms: i64,
    ) -> Result<MailboxReadResult, MailboxError> {
        let limit = limit
            .unwrap_or(MAILBOX_READ_DEFAULT_LIMIT)
            .clamp(1, MAILBOX_READ_MAX_LIMIT) as usize;
        let max_page_bytes = max_page_bytes.max(512);

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| MailboxError::Internal(format!("begin read tx: {e}")))?;

        evict_expired_tx(&tx, now_ms)?;

        let oldest_retained_seq = authenticate_mailbox_tx(&tx, token_id, peer_id, mailbox_token)?;
        let missed = (after_seq > 0 && after_seq.saturating_add(1) < oldest_retained_seq)
            || (after_seq == 0 && oldest_retained_seq > 1);

        let mut stmt = tx
            .prepare(
                "SELECT seq, from_thread_id, from_host, kind, text, in_reply_to_input_id, created_at_ms
                 FROM external_mailbox_messages
                 WHERE peer_id = ?1 AND seq > ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
            )
            .map_err(|e| MailboxError::Internal(format!("prepare read query: {e}")))?;

        let after_seq_i64 = after_seq.min(i64::MAX as u64) as i64;
        let rows = stmt
            .query_map(params![peer_id, after_seq_i64, (limit + 1) as i64], |r| {
                let kind_raw: String = r.get(3)?;
                Ok(MailboxMessage {
                    seq: r.get::<_, i64>(0)?.max(0) as u64,
                    from_thread_id: r.get(1)?,
                    from_host: r.get(2)?,
                    kind: MailboxMessageKind::parse(&kind_raw),
                    text: r.get(4)?,
                    in_reply_to_input_id: r.get(5)?,
                    created_at_ms: r.get(6)?,
                })
            })
            .map_err(|e| MailboxError::Internal(format!("execute read query: {e}")))?;

        let mut fetched = Vec::with_capacity(limit + 1);
        for row in rows {
            fetched.push(row.map_err(|e| MailboxError::Internal(format!("decode msg row: {e}")))?);
        }
        drop(stmt);
        tx.commit()
            .map_err(|e| MailboxError::Internal(format!("commit read tx: {e}")))?;

        let mut messages = Vec::new();
        let mut packed_bytes = 256usize;
        let mut has_more = false;
        for msg in fetched {
            if messages.len() >= limit {
                has_more = true;
                break;
            }
            let est = msg.text.len() + msg.from_thread_id.len() + msg.from_host.len() + 128;
            if !messages.is_empty() && packed_bytes.saturating_add(est) > max_page_bytes {
                has_more = true;
                break;
            }
            packed_bytes = packed_bytes.saturating_add(est);
            messages.push(msg);
        }

        let next_after_seq = messages
            .last()
            .map(|m| m.seq)
            .unwrap_or_else(|| after_seq.max(oldest_retained_seq.saturating_sub(1)));

        Ok(MailboxReadResult {
            peer_id: peer_id.to_owned(),
            messages,
            next_after_seq,
            oldest_retained_seq,
            missed,
            has_more,
        })
    }

    /// Event-driven wait (`mailbox.wait`) bounded by `timeout_ms <= 25_000`, max 1 concurrent
    /// waiter per `peerId`, and max `64` active waiters globally.
    #[allow(clippy::too_many_arguments)]
    pub async fn wait(
        &self,
        token_id: &str,
        peer_id: &str,
        mailbox_token: &str,
        after_seq: u64,
        timeout_ms: Option<u64>,
        limit: Option<u32>,
        max_page_bytes: usize,
        now_fn: impl Fn() -> i64,
    ) -> Result<MailboxWaitResult, MailboxError> {
        let timeout_ms = timeout_ms.unwrap_or(MAILBOX_WAIT_DEFAULT_MS);
        if !(1..=MAILBOX_WAIT_MAX_MS).contains(&timeout_ms) {
            return Err(MailboxError::InvalidParams(format!(
                "timeoutMs must be between 1 and {MAILBOX_WAIT_MAX_MS}"
            )));
        }

        // Authenticate BEFORE acquiring a waiter slot so an unauthenticated caller can never hold
        // or DOS another session's single waiter slot!
        let initial = self.read(
            token_id,
            peer_id,
            mailbox_token,
            after_seq,
            limit,
            max_page_bytes,
            now_fn(),
        )?;
        if !initial.messages.is_empty() {
            return Ok(MailboxWaitResult {
                status: "delivered".into(),
                peer_id: initial.peer_id,
                messages: initial.messages,
                next_after_seq: initial.next_after_seq,
                oldest_retained_seq: initial.oldest_retained_seq,
                missed: initial.missed,
                has_more: initial.has_more,
            });
        }

        let (_guard, notify) = self.acquire_waiter(peer_id)?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);

        loop {
            // Pin and register `notified` BEFORE `self.read(...)` so a concurrent `send()` or
            // `close()` calling `Notify::notify_waiters()` between `read()` and `.await` is never
            // lost (P1-B5-1).
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let page = self.read(
                token_id,
                peer_id,
                mailbox_token,
                after_seq,
                limit,
                max_page_bytes,
                now_fn(),
            )?;
            if !page.messages.is_empty() {
                return Ok(MailboxWaitResult {
                    status: "delivered".into(),
                    peer_id: page.peer_id,
                    messages: page.messages,
                    next_after_seq: page.next_after_seq,
                    oldest_retained_seq: page.oldest_retained_seq,
                    missed: page.missed,
                    has_more: page.has_more,
                });
            }
            let now_inst = tokio::time::Instant::now();
            if now_inst >= deadline {
                return Ok(MailboxWaitResult {
                    status: "timeout".into(),
                    peer_id: page.peer_id,
                    messages: Vec::new(),
                    next_after_seq: page.next_after_seq,
                    oldest_retained_seq: page.oldest_retained_seq,
                    missed: page.missed,
                    has_more: false,
                });
            }
            let remaining = deadline.saturating_duration_since(now_inst);
            let _ = tokio::time::timeout(remaining, notified).await;
        }
    }

    /// Close and immediately delete a mailbox, its messages, and its reply grants.
    pub fn close(
        &self,
        token_id: &str,
        peer_id: &str,
        mailbox_token: &str,
        now_ms: i64,
    ) -> Result<MailboxCloseResult, MailboxError> {
        {
            let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| MailboxError::Internal(format!("begin close tx: {e}")))?;
            evict_expired_tx(&tx, now_ms)?;
            authenticate_mailbox_tx(&tx, token_id, peer_id, mailbox_token)?;
            tx.execute(
                "DELETE FROM external_mailboxes WHERE peer_id = ?1",
                params![peer_id],
            )
            .map_err(|e| MailboxError::Internal(format!("delete mailbox: {e}")))?;
            tx.commit()
                .map_err(|e| MailboxError::Internal(format!("commit close tx: {e}")))?;
        }
        self.notify_peer(peer_id);
        Ok(MailboxCloseResult {
            peer_id: peer_id.to_owned(),
            closed: true,
        })
    }

    /// Periodic sweeper removing expired mailboxes and cascading messages/grants.
    pub fn sweep_expired(&self, now_ms: i64) -> Result<usize, MailboxError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| MailboxError::Internal(format!("begin sweep tx: {e}")))?;
        let removed = evict_expired_tx(&tx, now_ms)?;
        tx.commit()
            .map_err(|e| MailboxError::Internal(format!("commit sweep tx: {e}")))?;
        Ok(removed)
    }

    fn acquire_waiter(&self, peer_id: &str) -> Result<(WaiterGuard, Arc<Notify>), MailboxError> {
        let mut guard = self.waiters.lock().unwrap_or_else(|p| p.into_inner());
        if guard.active.contains(peer_id) {
            return Err(MailboxError::WaiterConflict(
                "another mailbox.wait is already active for this peerId".into(),
            ));
        }
        if guard.active.len() >= MAILBOX_MAX_GLOBAL_WAITERS {
            return Err(MailboxError::ResourceExhausted(format!(
                "host reached the maximum of {MAILBOX_MAX_GLOBAL_WAITERS} concurrent mailbox.wait callers"
            )));
        }
        guard.active.insert(peer_id.to_owned());
        let notify = guard
            .notifiers
            .entry(peer_id.to_owned())
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone();
        Ok((
            WaiterGuard {
                state: self.waiters.clone(),
                peer_id: peer_id.to_owned(),
            },
            notify,
        ))
    }

    fn notify_peer(&self, peer_id: &str) {
        let notify = {
            let guard = self.waiters.lock().unwrap_or_else(|p| p.into_inner());
            guard.notifiers.get(peer_id).cloned()
        };
        if let Some(n) = notify {
            n.notify_waiters();
        }
    }
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

/// Sanitize and format a read-only external provenance banner for the target GOAT 2 thread.
pub fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

pub fn format_external_provenance(peer_id: &str, label: &str) -> String {
    let clean_label = sanitize_short_field(label, MAILBOX_MAX_LABEL_CHARS);
    if clean_label.is_empty() {
        format!("[External MCP peer: {peer_id}]")
    } else {
        format!("[External MCP peer: {peer_id} ({clean_label})]")
    }
}

pub fn is_valid_peer_id(peer_id: &str) -> bool {
    let Some(rest) = peer_id.strip_prefix("ext:") else {
        return false;
    };
    let Some((tok, suffix)) = rest.rsplit_once(':') else {
        return false;
    };
    !tok.is_empty()
        && tok.len() <= 128
        && tok
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && suffix.len() == 16
        && suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn sanitize_short_field(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for ch in raw.trim().chars() {
        if ch.is_control() {
            if !last_space && !out.is_empty() {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        if matches!(ch, '[' | ']') {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        last_space = false;
        out.push(ch);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_owned()
}

fn authenticate_mailbox_tx(
    tx: &rusqlite::Transaction<'_>,
    token_id: &str,
    peer_id: &str,
    mailbox_token: &str,
) -> Result<u64, MailboxError> {
    let peer_id = peer_id.trim();
    if !is_valid_peer_id(peer_id) || mailbox_token.is_empty() || mailbox_token.len() > 256 {
        return Err(MailboxError::PermissionDenied(
            "invalid external mailbox credentials".into(),
        ));
    }
    let row: Option<(String, Vec<u8>, i64)> = tx
        .query_row(
            "SELECT token_id, mailbox_token_hash, oldest_retained_seq
             FROM external_mailboxes
             WHERE peer_id = ?1",
            params![peer_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| MailboxError::Internal(format!("authenticate mailbox query: {e}")))?;

    let Some((owner_token, stored_hash, oldest_retained_seq)) = row else {
        return Err(MailboxError::NotFound(
            "external mailbox not found or expired".into(),
        ));
    };
    let candidate_hash = sha256_bytes(mailbox_token.as_bytes());
    let token_matches = ct_eq_slice(owner_token.as_bytes(), token_id.as_bytes());
    let secret_matches = ct_eq_slice(&stored_hash, &candidate_hash);
    if !token_matches || !secret_matches {
        return Err(MailboxError::PermissionDenied(
            "invalid external mailbox credentials".into(),
        ));
    }
    Ok(oldest_retained_seq.max(1) as u64)
}

fn evict_expired_tx(tx: &rusqlite::Transaction<'_>, now_ms: i64) -> Result<usize, MailboxError> {
    tx.execute(
        "DELETE FROM external_mailboxes WHERE expires_at_ms <= ?1",
        params![now_ms],
    )
    .map_err(|e| MailboxError::Internal(format!("evict expired mailboxes: {e}")))
}

fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(input);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn hash_send_payload(
    kind: MailboxMessageKind,
    in_reply_to_input_id: Option<&str>,
    text: &str,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_str().as_bytes());
    hasher.update([0u8]);
    if let Some(id) = in_reply_to_input_id {
        hasher.update(id.as_bytes());
    }
    hasher.update([0u8]);
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn ct_eq_slice(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
