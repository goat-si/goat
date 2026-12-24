//! Keyed MCP calls survive a host restart (lane E item from P5-P's review; v1
//! `apps/server/src/mcp/ToolAdmission.ts` table `mcp_request_reservations` @916b5ccc1b2): a keyed
//! call is reserved as running before it runs and its outcome, refusals included, is kept for
//! 24 h (v1 `KEY_LIFETIME_HOURS`) in `<dataDir>/mcp-keys/mcp-keys.sqlite`, so a retry after a restart replays
//! it instead of running again. Only a retryable error (nothing ran) releases the key (v1
//! `settlementOf`, envelope.ts:393-408). A row still running from an earlier start belongs to a
//! host that stopped mid-call: its outcome is unknown (v1 boot ids).
//!
//! Tool payloads can carry secrets (lane E): the file and its -wal/-shm are 0600, rows are never
//! logged, arguments are kept only as a salted digest for the same-key-other-arguments check,
//! and a result is kept only to replay it, up to [MAX_RESULT_BYTES] (a larger one replays as an
//! unknown outcome).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::api::SurfaceResult;

/// v1 `KEY_LIFETIME_HOURS`: completed keys live at least this long.
pub const KEY_LIFETIME_MS: i64 = 24 * 60 * 60 * 1000;
const DIR: &str = "mcp-keys";
const FILE: &str = "mcp-keys.sqlite";
const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const MCP_KEYS_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;
/// The largest result kept for a replay (the store's own inline bound,
/// goat2_contracts::limits::BLOB_THRESHOLD_BYTES); a larger outcome replays as unknown.
pub const MAX_RESULT_BYTES: usize = goat2_contracts::limits::BLOB_THRESHOLD_BYTES;

/// (thread id, path, clientRequestId): keys are per calling thread, as the memory map was.
pub type Key = (String, String, String);

/// The key the MCP router reserves for a keyed call: what a domain that settles its own key
/// ([crate::api::McpHost::settles_own_key]) passes to the *_in functions.
pub fn key_for(thread_id: &str, path: &str, client_request_id: &str) -> Key {
    (
        thread_id.to_owned(),
        path.to_owned(),
        client_request_id.to_owned(),
    )
}

/// A key's row as a domain sees it ([KeyStore::state_in]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyState {
    /// running | admitted | completed | unknown
    pub state: String,
    /// Reserved by this host start (a running row from another start is an unknown outcome).
    pub this_boot: bool,
    pub expires_at: i64,
}

pub enum Found {
    /// No live row: reserved now as running (this start).
    Reserved,
    /// The completed outcome of an earlier call with these arguments.
    Replay(Box<SurfaceResult>),
    /// The key was used with other arguments.
    Mismatch,
    /// Reserved by an earlier host start that stopped mid-call (or its outcome was never
    /// written): what it did is unknown.
    Unknown,
}

/// Another kind of keyed record kept in this file (owner: one keyed-outcome store per host, so
/// every key shares one folder, one privacy check and one cleanup). A domain lives in its own
/// module under `mcp/key_domains/` and is listed in [DOMAINS]; it reaches the connection through
/// [KeyStore::with_db], keeps payloads as [KeyStore::digest] values, and never logs a row.
pub trait KeyDomain: Sync {
    /// Its own tables (`CREATE TABLE IF NOT EXISTS ...`), run at every open.
    fn schema(&self) -> &'static str;
    /// Drop its expired rows (never one whose outcome is still open); at open and hourly. An
    /// error (a row that fails its own checks, say) is logged and skipped: the store still opens
    /// and the other domains still prune, since a prune that did not run only keeps rows.
    fn prune(&self, db: &Connection, now_ms: i64) -> rusqlite::Result<usize>;
    /// For the log line when its prune fails (never row content).
    fn name(&self) -> &'static str {
        "a key domain"
    }
}

/// The domains sharing the file besides the MCP keys themselves: one line per domain.
static DOMAINS: &[&dyn KeyDomain] = &[
    &crate::core::command_receipts::DOMAIN,
    &super::key_domains::merge_back::DOMAIN,
    &super::key_domains::operation_cancel::DOMAIN,
];

/// The host's keyed-record store, opened once per host start ([open_handle]) and shared by the
/// MCP router and the host's commands.
#[derive(Clone)]
pub struct KeysHandle(pub Keys);

#[derive(Clone)]
pub enum Keys {
    /// A host without a data dir (tests): this start only.
    Memory,
    Durable(Arc<KeyStore>),
    /// The data dir's store could not be opened privately: keyed calls are refused (nothing
    /// runs), never run unrecorded (review P1).
    Unavailable,
}

impl KeysHandle {
    /// The durable store, if this host has one (not without a data dir, not when it could not
    /// be opened privately).
    pub fn durable(&self) -> Option<&Arc<KeyStore>> {
        match &self.0 {
            Keys::Durable(store) => Some(store),
            Keys::Memory | Keys::Unavailable => None,
        }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Open the keyed-record store under `data_dir` and prune it hourly. Never logs a row.
pub fn open_handle(data_dir: Option<PathBuf>) -> KeysHandle {
    open_handle_explained(data_dir).0
}

/// [open_handle], with the reason when the store is unavailable (what the host reports once:
/// on Windows it says what the person can do, review R2).
pub fn open_handle_explained(data_dir: Option<PathBuf>) -> (KeysHandle, Option<String>) {
    let Some(dir) = data_dir else {
        return (KeysHandle(Keys::Memory), None);
    };
    // Windows too: see the windows module (pinned, verified owner-only folder and file).
    let store = match KeyStore::open(&dir, now_ms()) {
        Ok(store) => Arc::new(store),
        Err(err) => {
            tracing::warn!(%err, "keyed outcome store unavailable: keyed calls are refused");
            return (KeysHandle(Keys::Unavailable), Some(err.to_string()));
        }
    };
    store.ensure_pruning();
    (KeysHandle(Keys::Durable(store)), None)
}

pub struct KeyStore {
    /// Declared before `_pins`, and fields drop in that order: SQLite closes, and empties or
    /// removes its -wal and -shm, while the folder and the database are still pinned.
    db: Mutex<Connection>,
    /// Random per file: arguments are kept as sha256(salt, arguments).
    salt: Vec<u8>,
    /// This host start; a running row with another one was left by a host that stopped.
    boot: String,
    domains: &'static [&'static dyn KeyDomain],
    /// Set once the hourly prune runs: started from the first call inside a Tokio runtime
    /// (an open outside one, e.g. a first synchronous use, starts it later; review P2).
    pruning: AtomicBool,
    /// Counts mutating store operations between best-effort incremental vacuum + WAL checkpoints.
    writes_since_maintenance: AtomicU64,
    /// Tests: fail the n-th with_db call from now (0 = never).
    #[cfg(any(test, feature = "test-support"))]
    pub fail_with_db: std::sync::atomic::AtomicUsize,
    /// Windows: the pinned data dir, folder and database (see the windows module); after `db`.
    #[cfg(windows)]
    _pins: windows::Pins,
}

/// A clean stop leaves an empty log, so the next start has no outcomes to read back from it, also
/// when another connection keeps SQLite's own close from doing it. Best effort and never waiting:
/// a log that is in use stays, and the next open reads it.
impl Drop for KeyStore {
    fn drop(&mut self) {
        let db = match self.db.try_lock() {
            Ok(db) => db,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        // Without this the checkpoint would wait up to SQLITE_BUSY_TIMEOUT_MS for a reader.
        if db.busy_timeout(Duration::ZERO).is_ok() {
            let _ = db.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |_| Ok(()));
        }
    }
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
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        let _ = conn.execute_batch("VACUUM;");
    }
    Ok(())
}

fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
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

impl KeyStore {
    pub fn open(data_dir: &Path, now_ms: i64) -> rusqlite::Result<Self> {
        Self::open_with(data_dir, now_ms, DOMAINS)
    }

    fn open_with(
        data_dir: &Path,
        now_ms: i64,
        domains: &'static [&'static dyn KeyDomain],
    ) -> rusqlite::Result<Self> {
        // Its own folder, private to this user by mode and by ACL (macOS: no ACL entries;
        // Windows: the windows module), as the host's private staging folders are (review r3 P1).
        let dir = data_dir.join(DIR);
        let path = dir.join(FILE);
        #[cfg(not(windows))]
        {
            private_dir(&dir).map_err(not_private)?;
            private_file(&path).map_err(not_private)?;
        }
        #[cfg(windows)]
        let pins = windows::private_store(data_dir).map_err(not_private)?;
        #[cfg(all(test, windows))]
        windows::before_sqlite_open(&dir);
        let db = Connection::open(&path)?;
        #[cfg(windows)]
        windows::still_pinned(&pins, &dir, &path).map_err(not_private)?;
        db.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
        configure_auto_vacuum(&db)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS mcp_keys (
                thread_id TEXT NOT NULL,
                path TEXT NOT NULL,
                client_request_id TEXT NOT NULL,
                args_digest TEXT NOT NULL,
                state TEXT NOT NULL,
                boot TEXT NOT NULL,
                result TEXT,
                expires_at INTEGER NOT NULL,
                PRIMARY KEY (thread_id, path, client_request_id)
             );",
        )?;
        // SQLite has made its side files by now: exact before anything else can go wrong.
        #[cfg(windows)]
        windows::secure_new_side_files(data_dir, &path).map_err(not_private)?;
        for domain in domains {
            db.execute_batch(domain.schema())?;
        }
        let salt: Option<Vec<u8>> = db
            .query_row("SELECT value FROM meta WHERE name = 'salt'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let salt = match salt {
            Some(salt) => salt,
            None => {
                use rand::RngCore;
                let mut salt = vec![0u8; 32];
                rand::rng().fill_bytes(&mut salt);
                db.execute(
                    "INSERT INTO meta (name, value) VALUES ('salt', ?1)",
                    params![salt],
                )?;
                salt
            }
        };
        // SQLite gives -wal and -shm the main file's mode; set them too in case they predate it.
        // (Windows: leftovers were secured before the open, new ones right after it.)
        #[cfg(not(windows))]
        {
            private_file(&path).map_err(not_private)?;
            for suffix in ["-wal", "-shm"] {
                let mut side = path.clone().into_os_string();
                side.push(suffix);
                let side = Path::new(&side);
                if side.exists() {
                    private_file(side).map_err(not_private)?;
                }
            }
        }
        let store = Self {
            db: Mutex::new(db),
            salt,
            boot: uuid::Uuid::new_v4().simple().to_string(),
            domains,
            pruning: AtomicBool::new(false),
            writes_since_maintenance: AtomicU64::new(0),
            #[cfg(any(test, feature = "test-support"))]
            fail_with_db: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(windows)]
            _pins: pins,
        };
        store.prune(now_ms)?;
        Ok(store)
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls writers on `SQLITE_BUSY`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn maintain(&self, truncate: bool) {
        let db = crate::sync::lock(&self.db);
        maintain_sqlite(&db, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    fn maybe_maintain_locked(&self, db: &Connection) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= MCP_KEYS_MAINTENANCE_WRITE_INTERVAL {
            maintain_sqlite(db, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
    }

    /// Start the hourly prune if it does not run yet and a Tokio runtime is current; true once
    /// it runs. The task holds the store weakly, so it never keeps it alive.
    pub fn ensure_pruning(self: &Arc<Self>) -> bool {
        use std::sync::atomic::Ordering;
        if self.pruning.load(Ordering::Acquire) {
            return true;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return false;
        };
        if self.pruning.swap(true, Ordering::AcqRel) {
            return true;
        }
        let weak = Arc::downgrade(self);
        runtime.spawn(async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
            every.tick().await;
            loop {
                every.tick().await;
                let Some(store) = weak.upgrade() else { return };
                let _ = tokio::task::spawn_blocking(move || store.prune(now_ms())).await;
            }
        });
        true
    }

    /// Drop expired completed rows (at open, on each reservation and on the host's timer), so
    /// the file holds about a day of answered keyed calls. A row still running (a call under
    /// way, or one a stopped host never settled) is kept: its outcome stays unknown and its key
    /// never runs again (v1 deletes only completed rows; review P1).
    pub fn prune(&self, now_ms: i64) -> rusqlite::Result<usize> {
        let db = crate::sync::lock(&self.db);
        let mut pruned = db.execute(
            "DELETE FROM mcp_keys WHERE state = 'completed' AND expires_at <= ?1",
            params![now_ms],
        )?;
        for domain in self.domains {
            // One domain's bad row must not shut every keyed call out of the store: a skipped
            // prune only keeps rows. The error names the domain and the SQLite error, no row.
            match domain.prune(&db, now_ms) {
                Ok(n) => pruned += n,
                Err(err) => {
                    tracing::warn!(domain = domain.name(), %err, "key domain prune failed; its rows are kept")
                }
            }
        }
        if pruned > 0 {
            maintain_sqlite(&db, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
        }
        Ok(pruned)
    }

    /// The one connection, under its lock, for a [KeyDomain]'s own queries (use
    /// `db.transaction()` for a compare-and-set). Blocking: call it in `spawn_blocking`.
    /// Inside it use only the *_in functions: the plain ones (reserve, complete, ...) take the
    /// same lock and would deadlock.
    #[allow(dead_code)] // the first domains (P5-K merge-back, P5-M approvals) land next
    pub fn with_db<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        #[cfg(any(test, feature = "test-support"))]
        {
            let n = self.fail_with_db.load(Ordering::SeqCst);
            if n > 0 {
                self.fail_with_db.store(n - 1, Ordering::SeqCst);
                if n == 1 {
                    return Err(rusqlite::Error::InvalidQuery);
                }
            }
        }
        let mut db = crate::sync::lock(&self.db);
        let out = f(&mut db);
        if out.is_ok() {
            self.maybe_maintain_locked(&db);
        }
        out
    }

    /// This host start's id: a row a domain marked as under way with another one was left by a
    /// host that stopped mid-way.
    #[allow(dead_code)] // the first domains land next
    pub fn boot(&self) -> &str {
        &self.boot
    }

    /// sha256(this file's salt, canonical JSON): how a domain keeps a payload it only compares.
    pub fn digest(&self, args: &Value) -> String {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        hasher.update(&self.salt);
        hasher.update(canonical(args).to_string().as_bytes());
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Look the key up and reserve it when it is free. Expired rows go first (v1 deletes
    /// completed rows past `expires_at` on each reservation; here every expired row, so the file
    /// stays bounded by a day of keyed calls).
    pub fn reserve(&self, key: &Key, args: &Value, now_ms: i64) -> rusqlite::Result<Found> {
        let db = crate::sync::lock(&self.db);
        let found = self.reserve_in(&db, key, args, now_ms)?;
        if matches!(found, Found::Reserved) {
            self.maybe_maintain_locked(&db);
        }
        Ok(found)
    }

    /// [KeyStore::reserve] on a connection (or transaction) the caller holds through
    /// [KeyStore::with_db]: how a domain admits its record and the key atomically.
    pub fn reserve_in(
        &self,
        db: &Connection,
        key: &Key,
        args: &Value,
        now_ms: i64,
    ) -> rusqlite::Result<Found> {
        db.execute(
            "DELETE FROM mcp_keys WHERE state = 'completed' AND expires_at <= ?1",
            params![now_ms],
        )?;
        let digest = self.digest(args);
        let row: Option<(String, String, Option<String>, String)> = db
            .query_row(
                "SELECT args_digest, state, result, boot FROM mcp_keys
                 WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3",
                params![key.0, key.1, key.2],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((stored, state, result, boot)) = row else {
            db.execute(
                "INSERT INTO mcp_keys (thread_id, path, client_request_id, args_digest, state, boot, expires_at)
                 VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6)",
                params![
                    key.0,
                    key.1,
                    key.2,
                    digest,
                    self.boot,
                    now_ms + KEY_LIFETIME_MS
                ],
            )?;
            return Ok(Found::Reserved);
        };
        if stored != digest {
            return Ok(Found::Mismatch);
        }
        // An admitted row (a domain's accepted answer, [KeyStore::admit_in]) replays while this
        // start runs; from an earlier start its outcome is unknown, as a running row's.
        let replayable = state == "completed" || (state == "admitted" && boot == self.boot);
        Ok(match (replayable, result) {
            (true, Some(result)) => match serde_json::from_str(&result) {
                Ok(result) => Found::Replay(Box::new(result)),
                Err(_) => Found::Unknown,
            },
            _ => Found::Unknown,
        })
    }

    /// The call answered with an outcome to keep (anything but a release). Kept for
    /// [KEY_LIFETIME_MS] from now, the completion: a call that ran longer than a day is still
    /// replayed, never run again (P5-M review; v1 counts from the reservation,
    /// ToolAdmission.ts:214, which lets such a key expire as it completes).
    pub fn complete(&self, key: &Key, result: &SurfaceResult, now_ms: i64) -> rusqlite::Result<()> {
        let db = crate::sync::lock(&self.db);
        self.complete_in(&db, key, result, now_ms)?;
        self.maybe_maintain_locked(&db);
        Ok(())
    }

    /// The key's row, read inside the caller's transaction: a domain checks the router's
    /// reservation is this start's running row before linking its record to it.
    pub fn state_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<Option<KeyState>> {
        db.query_row(
            "SELECT state, boot, expires_at FROM mcp_keys
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3",
            params![key.0, key.1, key.2],
            |r| {
                let boot: String = r.get(1)?;
                Ok(KeyState {
                    state: r.get(0)?,
                    this_boot: boot == self.boot,
                    expires_at: r.get(2)?,
                })
            },
        )
        .optional()
    }

    /// A domain that settles its own key ([crate::api::McpHost::settles_own_key]) records its
    /// accepted answer inside its admission transaction: until it settles, a retry in this host
    /// start replays that answer; after a restart the outcome is unknown. Acts only on this
    /// start's running row; an answer over [MAX_RESULT_BYTES] is refused, and the domain then
    /// settles the key (unknown_in, or release_in when nothing ran) before its handler returns:
    /// a row still running when the handler returns is taken by the router as an early refusal.
    #[allow(dead_code)] // the first domain that settles its own key (P5-M operations) lands next
    pub fn admit_in(
        &self,
        db: &Connection,
        key: &Key,
        accepted: &SurfaceResult,
    ) -> rusqlite::Result<()> {
        let accepted = serde_json::to_string(accepted)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        if accepted.len() > MAX_RESULT_BYTES {
            return Err(rusqlite::Error::ToSqlConversionFailure(
                "accepted answer too large to keep".into(),
            ));
        }
        let changed = db.execute(
            "UPDATE mcp_keys SET state = 'admitted', result = ?4
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?5
               AND state = 'running'",
            params![key.0, key.1, key.2, accepted, self.boot],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            Err(rusqlite::Error::QueryReturnedNoRows)
        }
    }

    /// [KeyStore::complete] inside the caller's transaction ([KeyStore::with_db]). A domain
    /// whose outcome is too large or cannot be serialized calls [KeyStore::unknown_in] instead.
    pub fn complete_in(
        &self,
        db: &Connection,
        key: &Key,
        result: &SurfaceResult,
        now_ms: i64,
    ) -> rusqlite::Result<()> {
        let result = serde_json::to_string(result)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        // Too large to keep: the key stays taken, and a replay says the outcome is unknown.
        let result = (result.len() <= MAX_RESULT_BYTES).then_some(result);
        let changed = db.execute(
            "UPDATE mcp_keys SET state = 'completed', result = ?4, expires_at = ?6
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?5
               AND state IN ('running', 'admitted')",
            params![
                key.0,
                key.1,
                key.2,
                result,
                self.boot,
                now_ms + KEY_LIFETIME_MS
            ],
        )?;
        // This start's open (running or admitted) row must still be there; otherwise the
        // outcome was not kept, and a settled row is never overwritten.
        if changed == 1 {
            Ok(())
        } else {
            Err(rusqlite::Error::QueryReturnedNoRows)
        }
    }

    /// Effects are uncertain (v1 `unknown`): the key stays taken, never expires (only completed
    /// rows do) and replays as an unknown outcome.
    pub fn unknown(&self, key: &Key) -> rusqlite::Result<()> {
        let db = crate::sync::lock(&self.db);
        self.unknown_in(&db, key)?;
        self.maybe_maintain_locked(&db);
        Ok(())
    }

    /// [KeyStore::unknown] inside the caller's transaction ([KeyStore::with_db]).
    pub fn unknown_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<()> {
        let changed = db.execute(
            "UPDATE mcp_keys SET state = 'unknown', result = NULL
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?4
               AND state IN ('running', 'admitted')",
            params![key.0, key.1, key.2, self.boot],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            Err(rusqlite::Error::QueryReturnedNoRows)
        }
    }

    /// Nothing ran (a retryable error): the key may be used again.
    pub fn release(&self, key: &Key) -> rusqlite::Result<()> {
        let db = crate::sync::lock(&self.db);
        self.release_in(&db, key)?;
        self.maybe_maintain_locked(&db);
        Ok(())
    }

    /// [KeyStore::release] inside the caller's transaction ([KeyStore::with_db]). Only this
    /// start's running row goes (nothing ran): an admitted, completed or unknown row stays.
    /// Releasing a key that is already gone is not an error (the router may release after a
    /// domain did).
    pub fn release_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<()> {
        db.execute(
            "DELETE FROM mcp_keys
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?4
               AND state = 'running'",
            params![key.0, key.1, key.2, self.boot],
        )?;
        Ok(())
    }

    /// Restart reconciliation for a domain: a key a stopped host left running or admitted is
    /// marked unknown, inside the domain's transaction with its own record, so a retry and the
    /// domain's reads agree. Acts only on rows from another start; true when it changed one.
    #[allow(dead_code)] // the first domain that settles its own key (P5-M operations) lands next
    pub fn orphan_unknown_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<bool> {
        let changed = db.execute(
            "UPDATE mcp_keys SET state = 'unknown', result = NULL
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot != ?4
               AND state IN ('running', 'admitted')",
            params![key.0, key.1, key.2, self.boot],
        )?;
        Ok(changed == 1)
    }
}

/// Create `path` readable by this user only (0600), or narrow an existing one; an error when
/// that cannot be ensured (the store then refuses keyed calls rather than keep payloads open).
#[cfg(not(windows))]
fn private_file(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if !path.exists() {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
        if mode != 0o600 {
            return Err(std::io::Error::other(
                "the keyed-outcome store is not private",
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Create `dir` (0700) if needed and make it this user's alone, by mode and ACL.
#[cfg(not(windows))]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(dir)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() || meta.permissions().mode() & 0o777 != 0o700 {
            return Err(std::io::Error::other(
                "the keyed-outcome folder is not private",
            ));
        }
    }
    crate::server::make_staging_private(dir)
}

/// Windows (reviews R1, R2): the store's data dir, folder and file are opened as handles that
/// refuse symlinks and junctions, their owner-only descriptor is read back (and, on the files,
/// set) on those handles (goat2_host_kit::owner_acl), and the handles stay open without
/// FILE_SHARE_DELETE for the store's lifetime, so nothing can be renamed, deleted or swapped
/// between the check and SQLite's open, nor while the store is in use.
///
/// Fail closed (R2): an existing store is used only when its folder reads back as this host
/// made it (the exact descriptor), its database is there, and the database and SQLite side files
/// (-wal, -shm, -journal: a leftover one holds pages SQLite reads or replays on open) are
/// owner-only: they name no other account, and are made exact before SQLite opens them (a side file
/// may be owned by Administrators, as an elevated GOAT leaves it, #7004). A file
/// another program holds open (a sharing or lock violation) is not recorded and is tried again on
/// the next keyed call. Anything else (permissions changed by a backup/restore or by hand, a junction, a
/// folder without its database) is never renamed, reset or reused: the store is unavailable,
/// keyed calls are refused (no clientRequestId runs twice), and the reason is reported (the
/// host logs it once in its diagnostics) with the only way out: a person resets the store on
/// purpose (quit GOAT, move mcp-keys, any mcp-keys.untrusted-* and mcp-keys.refused out of the
/// data folder, start again; its saved outcomes are not carried over). Every refusal caused by
/// the store's ACL or identity checks is recorded in mcp-keys.refused (or reported as
/// unrecorded), which keeps it refused even if its permissions read as exact again (only a
/// refusal proven to be an older build's mistake, of a store unchanged since, is lifted); later
/// open/init failures on a verified owner-only store (SQLite open, WAL/schema init, pin
/// re-check, prune) and the data-folder pin / marker lookup itself are transient, are not
/// recorded, and are retried on the next start: the marker exists for handles kept while the
/// ACLs were not owner-only, and these failures never open a permissive store. Restoring
/// permissions is never offered as a fix: handles
/// another account opened while the store was permissive survive an ACL change (coordinator
/// 2026-12-05: decision (b) plus the refusal marker). Only a missing store is made,
/// and it is made whole under a staging name (mcp-keys.creating-<uuid>, folder and database with
/// the exact descriptor) and then renamed into place, so an interrupted creation never leaves a
/// half-made store under the real name. A store that was set aside (mcp-keys.untrusted-*) with
/// none in its place also fails closed: the next start does not begin empty.
#[cfg(windows)]
mod windows;

fn not_private(err: std::io::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(err))
}

/// Object keys sorted at every level, so the same arguments in another key order (serde_json
/// keeps insertion order in this build) digest the same (review P2).
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), canonical(&map[k])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests;

/// Windows: durable keys behind a verified owner-only ACL (GOAT 2 Windows lane).
#[cfg(all(test, windows))]
mod windows_tests;
