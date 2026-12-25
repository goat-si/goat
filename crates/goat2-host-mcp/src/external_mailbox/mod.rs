//! Durable SQLite store for external MCP bidirectional session mailboxes
//! (`<data_dir>/external_mailboxes.sqlite`).
//!
//! Each external MCP session registers its own server-minted `peerId` (`ext:<tokenId>:<rand16hex>`)
//! and 256-bit `mailboxToken` (stored ONLY as a 32-byte SHA-256 hash and verified in constant time).
//! This cleanly isolates dozens of concurrent sessions/subagents sharing a single MCP bearer token,
//! survives `goat2-host` restarts, enforces strict per-token/global/per-mailbox/waiter caps, and
//! gives GOAT 2 threads a server-authorized `mailbox.send` return path.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use goat2_host_kit::sqlite_journal::Journal;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, watch};

use crate::api::{
    ErrorCode, MailboxCloseResult, MailboxMessage, MailboxMessageKind, MailboxReadResult,
    MailboxRegisterResult, MailboxSendResult, MailboxWaitResult, SurfaceError,
};

mod ops;
#[cfg(test)]
mod w8_hardening_tests;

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
pub const MAX_ACTIVE_MAILBOX_WATCHERS: usize = 128;

pub const MAILBOX_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 32 * 1024 * 1024;
const SQLITE_BUSY_TIMEOUT_MS: i64 = 5_000;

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
CREATE INDEX IF NOT EXISTS idx_ext_mb_idem_peer_seq
    ON external_mailbox_idempotency(peer_id, seq);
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

struct WaiterState {
    active: HashSet<String>,
    notifiers: HashMap<String, Arc<Notify>>,
    count_tx: watch::Sender<usize>,
}

impl Default for WaiterState {
    fn default() -> Self {
        let (count_tx, _count_rx) = watch::channel(0);
        Self {
            active: HashSet::new(),
            notifiers: HashMap::new(),
            count_tx,
        }
    }
}

struct WaiterGuard {
    state: Arc<Mutex<WaiterState>>,
    peer_id: String,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.active.remove(&self.peer_id);
        let active_len = guard.active.len();
        guard.count_tx.send_replace(active_len);
        if let Some(n) = guard.notifiers.get(&self.peer_id)
            && Arc::strong_count(n) <= 1
        {
            guard.notifiers.remove(&self.peer_id);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MailboxWatcherKey {
    pub peer_id: String,
    pub host_key: String,
    pub thread_id: String,
    pub input_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatcherAcquireRejection {
    Duplicate,
    CapacityReached,
}

pub struct MailboxWatcherGuard {
    watchers: Arc<Mutex<HashSet<MailboxWatcherKey>>>,
    key: MailboxWatcherKey,
}

impl Drop for MailboxWatcherGuard {
    fn drop(&mut self) {
        let mut guard = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&self.key);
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
    watchers: Arc<Mutex<HashSet<MailboxWatcherKey>>>,
    db_path: Option<Arc<PathBuf>>,
}

impl std::fmt::Debug for ExternalMailboxStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalMailboxStore")
            .finish_non_exhaustive()
    }
}

impl ExternalMailboxStore {
    /// Open or create `<data_dir>/external_mailboxes.sqlite` with symlink refusal,
    /// `SQLITE_OPEN_NOFOLLOW`, `0o600` permissions on `.sqlite`/`-wal`/`-shm`, incremental
    /// `auto_vacuum`, bounded WAL `journal_size_limit`, and foreign keys.
    pub fn open(path: &Path) -> Result<Self, MailboxError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            builder
                .create(parent)
                .map_err(|e| MailboxError::Internal(format!("create mailbox dir: {e}")))?;
        }
        // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, and macOS system paths
        // such as /var -> /private/var are symlinks: canonicalize the parent directory once while
        // keeping the target DB and sidecar paths strictly non-symlink/regular files.
        let resolved;
        let db_path: &Path = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                resolved = std::fs::canonicalize(parent)
                    .map_err(|e| MailboxError::Internal(format!("canonicalize mailbox dir: {e}")))?
                    .join(name);
                &resolved
            }
            _ => path,
        };
        ensure_not_symlink_or_special(db_path)?;
        ensure_not_symlink_or_special(&sidecar_path(db_path, "-wal"))?;
        ensure_not_symlink_or_special(&sidecar_path(db_path, "-shm"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            if matches!(
                std::fs::symlink_metadata(db_path),
                Err(ref err) if err.kind() == std::io::ErrorKind::NotFound
            ) {
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(db_path)
                {
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        ensure_not_symlink_or_special(db_path)?;
                    }
                    Err(err) => {
                        return Err(MailboxError::Internal(format!("create mailbox db: {err}")));
                    }
                }
            }
            restrict_file_0600(db_path)?;
        }
        let open_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(db_path, open_flags)
            .map_err(|e| MailboxError::Internal(format!("open mailbox db: {e}")))?;
        let store = Self::init_connection(conn, Some(db_path.to_path_buf()))?;
        harden_sqlite_files(db_path)?;
        Ok(store)
    }

    /// Open an in-memory SQLite mailbox store (for unit tests without filesystem overhead).
    pub fn open_in_memory() -> Result<Self, MailboxError> {
        let conn = Connection::open_in_memory()
            .map_err(|e| MailboxError::Internal(format!("open in-memory mailbox db: {e}")))?;
        Self::init_connection(conn, None)
    }

    fn init_connection(conn: Connection, db_path: Option<PathBuf>) -> Result<Self, MailboxError> {
        conn.pragma_update(None, "busy_timeout", SQLITE_BUSY_TIMEOUT_MS)
            .map_err(|e| MailboxError::Internal(format!("mailbox busy_timeout: {e}")))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| MailboxError::Internal(format!("mailbox foreign_keys: {e}")))?;
        if db_path.is_some() {
            let journal = Journal::prepare(&conn, "external-mailbox")
                .map_err(|e| MailboxError::Internal(format!("mailbox journal: {e}")))?;
            // Must be configured before journal_mode = WAL or table creation on a brand-new DB.
            configure_auto_vacuum(&conn)
                .map_err(|e| MailboxError::Internal(format!("mailbox auto_vacuum pragma: {e}")))?;
            journal
                .apply(&conn, "NORMAL")
                .map_err(|e| MailboxError::Internal(format!("mailbox journal pragma: {e}")))?;
            conn.pragma_update(None, "journal_size_limit", MAILBOX_JOURNAL_SIZE_LIMIT_BYTES)
                .map_err(|e| {
                    MailboxError::Internal(format!("mailbox journal_size_limit pragma: {e}"))
                })?;
        }
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|e| MailboxError::Internal(format!("mailbox schema init: {e}")))?;
        conn.pragma_update(None, "user_version", 1_i64)
            .map_err(|e| MailboxError::Internal(format!("mailbox user_version: {e}")))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            waiters: Arc::new(Mutex::new(WaiterState::default())),
            watchers: Arc::new(Mutex::new(HashSet::new())),
            db_path: db_path.map(Arc::new),
        })
    }

    fn harden_sidecars_best_effort(&self) {
        if let Some(ref path) = self.db_path {
            let _ = harden_sqlite_files(path);
        }
    }

    /// Acquire an RAII watcher slot deduplicated by `(peer_id, host_key, thread_id, input_id)`
    /// and capped globally at `MAX_ACTIVE_MAILBOX_WATCHERS`.
    pub fn acquire_watcher(
        &self,
        peer_id: impl Into<String>,
        host_key: impl Into<String>,
        thread_id: impl Into<String>,
        input_id: impl Into<String>,
    ) -> Result<MailboxWatcherGuard, WatcherAcquireRejection> {
        let key = MailboxWatcherKey {
            peer_id: peer_id.into(),
            host_key: host_key.into(),
            thread_id: thread_id.into(),
            input_id: input_id.into(),
        };
        let mut guard = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        if guard.contains(&key) {
            return Err(WatcherAcquireRejection::Duplicate);
        }
        if guard.len() >= MAX_ACTIVE_MAILBOX_WATCHERS {
            return Err(WatcherAcquireRejection::CapacityReached);
        }
        guard.insert(key.clone());
        Ok(MailboxWatcherGuard {
            watchers: self.watchers.clone(),
            key,
        })
    }

    /// Number of currently tracked active external mailbox watchers.
    pub fn active_watcher_count(&self) -> usize {
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// Number of currently active `mailbox.wait` callers.
    pub fn active_waiter_count(&self) -> usize {
        self.waiters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active
            .len()
    }

    /// Subscribe to live changes in `active_waiter_count()`.
    pub fn subscribe_active_waiter_count(&self) -> watch::Receiver<usize> {
        self.waiters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .count_tx
            .subscribe()
    }

    /// Returns `true` if `peer_id` exists and has not expired at `now_ms`.
    pub fn has_live_peer(&self, peer_id: &str, now_ms: i64) -> Result<bool, MailboxError> {
        let peer_id = peer_id.trim();
        if !is_valid_peer_id(peer_id) {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM external_mailboxes WHERE peer_id = ?1 AND expires_at_ms > ?2",
                params![peer_id, now_ms],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| MailboxError::Internal(format!("check live mailbox: {e}")))?;
        Ok(exists.is_some())
    }

    pub async fn has_live_peer_async(
        &self,
        peer_id: String,
        now_ms: i64,
    ) -> Result<bool, MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.has_live_peer(&peer_id, now_ms))
            .await
            .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
    }

    pub async fn register_async(
        &self,
        token_id: String,
        label: Option<String>,
        session_hint: Option<String>,
        ttl_sec: Option<u64>,
        now_ms: i64,
    ) -> Result<MailboxRegisterResult, MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store.register(
                &token_id,
                label.as_deref(),
                session_hint.as_deref(),
                ttl_sec,
                now_ms,
            )
        })
        .await
        .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
    }

    pub async fn verify_peer_for_token_async(
        &self,
        token_id: String,
        peer_id: String,
        now_ms: i64,
    ) -> Result<VerifiedPeerMeta, MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store.verify_peer_for_token(&token_id, &peer_id, now_ms)
        })
        .await
        .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
    }

    pub async fn grant_reply_async(
        &self,
        target_thread_id: String,
        peer_id: String,
        now_ms: i64,
    ) -> Result<(), MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.grant_reply(&target_thread_id, &peer_id, now_ms))
            .await
            .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
    }

    #[allow(clippy::too_many_arguments)] // -- mirrors the mailbox.send MCP arguments one to one
    pub async fn send_async(
        &self,
        peer_id: String,
        from_thread_id: String,
        from_host: String,
        kind: MailboxMessageKind,
        text: String,
        in_reply_to_input_id: Option<String>,
        client_request_id: Option<String>,
        require_grant_for_threads: Option<Vec<String>>,
        now_ms: i64,
    ) -> Result<MailboxSendResult, MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store.send(
                &peer_id,
                &from_thread_id,
                &from_host,
                kind,
                &text,
                in_reply_to_input_id.as_deref(),
                client_request_id.as_deref(),
                require_grant_for_threads.as_deref(),
                now_ms,
            )
        })
        .await
        .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
    }

    #[allow(clippy::too_many_arguments)] // -- mirrors the mailbox.read MCP arguments one to one
    pub async fn read_async(
        &self,
        token_id: String,
        peer_id: String,
        mailbox_token: String,
        after_seq: u64,
        limit: Option<u32>,
        max_page_bytes: usize,
        now_ms: i64,
    ) -> Result<MailboxReadResult, MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store.read(
                &token_id,
                &peer_id,
                &mailbox_token,
                after_seq,
                limit,
                max_page_bytes,
                now_ms,
            )
        })
        .await
        .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
    }

    pub async fn close_async(
        &self,
        token_id: String,
        peer_id: String,
        mailbox_token: String,
        now_ms: i64,
    ) -> Result<MailboxCloseResult, MailboxError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store.close(&token_id, &peer_id, &mailbox_token, now_ms)
        })
        .await
        .map_err(|e| MailboxError::Internal(format!("mailbox blocking task failed: {e}")))?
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
        let active_len = guard.active.len();
        guard.count_tx.send_replace(active_len);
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

/// Compute a deterministic, fixed-length (43-byte) `clientRequestId` for auto-mirrored replies so
/// long `peer_host`, `thread_id`, or `input_id` values never exceed
/// `MAILBOX_MAX_CLIENT_REQUEST_ID_CHARS` (128).
pub fn auto_reply_dedup_key(host_key: &str, thread_id: &str, input_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"auto_reply:v1\0");
    hasher.update(host_key.as_bytes());
    hasher.update([0u8]);
    hasher.update(thread_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(input_id.as_bytes());
    let digest = hasher.finalize();
    let sha256_hex = hex_lower(&digest);
    format!("auto_reply:{}", &sha256_hex[..32])
}

fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn ensure_not_symlink_or_special(path: &Path) -> Result<(), MailboxError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(MailboxError::Internal(format!(
            "mailbox db path must be a regular file (symlinks and special files are refused): {}",
            path.display()
        ))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(MailboxError::Internal(format!(
            "stat mailbox db path {}: {err}",
            path.display()
        ))),
    }
}

#[cfg(unix)]
fn restrict_file_0600(path: &Path) -> Result<(), MailboxError> {
    use std::os::unix::fs::PermissionsExt as _;
    ensure_not_symlink_or_special(path)?;
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(MailboxError::Internal(format!(
            "chmod 0600 mailbox file {}: {err}",
            path.display()
        ))),
    }
}

fn harden_sqlite_files(db_path: &Path) -> Result<(), MailboxError> {
    #[cfg(unix)]
    {
        restrict_file_0600(db_path)?;
        restrict_file_0600(&sidecar_path(db_path, "-wal"))?;
        restrict_file_0600(&sidecar_path(db_path, "-shm"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = db_path;
    }
    Ok(())
}

fn configure_auto_vacuum(conn: &Connection) -> rusqlite::Result<()> {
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
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.pragma_update(None, "auto_vacuum", "INCREMENTAL");
        let _ = conn.execute_batch("VACUUM;");
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS as u64));
    }
    Ok(())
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
