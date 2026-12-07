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
use std::sync::{Arc, Mutex};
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
    /// Windows: the pinned data dir, folder and database (see the windows module).
    #[cfg(windows)]
    _pins: windows::Pins,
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
        // (Windows: they inherit the pinned folder's one entry; leftovers were secured before
        // the open.)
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
        let db = self.db.lock().expect("mcp keys");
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
        let db = self.db.lock().expect("mcp keys");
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
        let mut db = self.db.lock().expect("mcp keys");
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
        let db = self.db.lock().expect("mcp keys");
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
        let db = self.db.lock().expect("mcp keys");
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
        let db = self.db.lock().expect("mcp keys");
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
        let db = self.db.lock().expect("mcp keys");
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
/// owner-only. Anything else (permissions changed by a backup/restore or by hand, a junction, a
/// folder without its database) is never renamed, reset or reused: the store is unavailable,
/// keyed calls are refused (no clientRequestId runs twice), and the reason is reported (the
/// host logs it once in its diagnostics) with the only way out: a person resets the store on
/// purpose (quit GOAT, move mcp-keys, any mcp-keys.untrusted-* and mcp-keys.refused out of the
/// data folder, start again; its saved outcomes are not carried over). Every refusal caused by
/// the store's ACL or identity checks is recorded in mcp-keys.refused (or reported as
/// unrecorded), which keeps it refused even if its permissions read as exact again; later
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
mod windows {
    use super::{DIR, FILE};
    use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict};
    use std::path::{Path, PathBuf};

    /// SQLite's side files next to the database.
    const SIDE_FILES: [&str; 3] = ["-wal", "-shm", "-journal"];

    /// The data dir, folder and database pins, in that order; held by the store.
    pub(super) struct Pins(Vec<Pinned>);

    fn side(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    }

    fn exists(path: &Path) -> std::io::Result<bool> {
        match std::fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// The refusal marker in the data folder (decision (b) + refusal marker, coordinator
    /// 2026-12-05): written owner-only on the first refusal of an existing store; while it
    /// exists the store is refused even if its permissions read as exact again.
    const MARKER: &str = "mcp-keys.refused";

    /// Why the store is refused, with the one thing the person can do: reset it on purpose
    /// (decision (b) after R2). Never "restore permissions and retry": another account may
    /// still hold handles it opened while the store was permissive, and an ACL change does not
    /// revoke them. `note` says whether the refusal was recorded.
    fn refused(why: String, note: &str) -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{why}, so GOAT will not open it and keyed MCP calls are refused. To reset it, \
                 quit GOAT, move the mcp-keys folder, any mcp-keys.untrusted-* folder and the \
                 {MARKER} file out of the data folder, and start GOAT again. The saved outcomes \
                 in it are not carried over{note}"
            ),
        )
    }

    /// Write the owner-only marker (CREATE_NEW with the exact descriptor; a junction or other
    /// reparse point at the path is never followed). Returns the note for the reason.
    fn record_refusal(data_dir: &Path) -> String {
        match Pinned::create(&data_dir.join(MARKER), Kind::File) {
            Ok(_) => String::new(),
            Err(err) => format!(
                ". This refusal could not be recorded ({:?}), so a later start may not \
                 remember it",
                err.kind()
            ),
        }
    }

    pub(super) fn private_store(data_dir: &Path) -> std::io::Result<Pins> {
        // The data dir itself must be a real folder: a junction's target is not what is checked.
        let data = Pinned::open_readonly(data_dir, Kind::Dir)?;
        let dir = data_dir.join(DIR);
        // A recorded refusal holds before anything in mcp-keys is opened, whatever the store's
        // permissions read now, and also with no mcp-keys folder (it may have been moved while
        // the marker stayed): only the full reset clears it.
        let marker = data_dir.join(MARKER);
        if exists(&marker)? {
            let missing = if exists(&dir)? {
                ""
            } else {
                " (no mcp-keys folder is present)"
            };
            return Err(refused(
                format!(
                    "a refusal of the key store is recorded in {}{missing}",
                    marker.display()
                ),
                "",
            ));
        }
        let existed = exists(&dir)?;
        if !existed {
            if let Some(aside) = set_aside_store(data_dir)? {
                return Err(refused(
                    format!(
                        "a key store was set aside ({}) and none is in its place",
                        aside.display()
                    ),
                    "",
                ));
            }
            create(data_dir, &dir)?;
        }
        match open_checked(&dir) {
            Ok(Ok((folder, db))) => Ok(Pins(vec![data, folder, db])),
            // Every refusal of a store that was already there is recorded (or says it could
            // not be): a non-exact result, and any error opening or checking it (READ_CONTROL
            // or FILE_READ_DATA denied, an unreadable side file, ...), whose reason it names.
            Ok(Err(why)) if existed => Err(refused(why, &record_refusal(data_dir))),
            Err(err) if existed => Err(refused(
                format!("the key store could not be opened or checked ({err})"),
                &record_refusal(data_dir),
            )),
            // The store this call just made: no refusal of an existing store to record.
            Ok(Err(why)) => Err(refused(why, "")),
            Err(err) => Err(err),
        }
    }

    /// Open and check the store folder, then secure its database and side files before
    /// SQLite opens anything; `Ok(Err(why))` when it is not exactly owner-only.
    fn open_checked(dir: &Path) -> std::io::Result<Result<(Pinned, Pinned), String>> {
        // A junction, symlink or file in place of the folder is refused. Only read: the folder
        // is never changed here.
        let folder = Pinned::open_readonly(dir, Kind::Dir)?;
        if let Err(why) = check(&folder, dir)? {
            return Ok(Err(why));
        }
        let path = dir.join(FILE);
        let db = Pinned::open(&path, Kind::File)?;
        db.make_exact()?;
        // Secured before SQLite opens anything; not held (SQLite deletes them), and inside the
        // pinned owner-only folder nobody else can replace them.
        for suffix in SIDE_FILES {
            let file = side(&path, suffix);
            if exists(&file)? {
                Pinned::open(&file, Kind::File)?.make_exact()?;
            }
        }
        Ok(Ok((folder, db)))
    }

    /// Make the store whole under a staging name, then give it its name (a rename never
    /// replaces a folder that appeared meanwhile).
    fn create(data_dir: &Path, dir: &Path) -> std::io::Result<()> {
        let staging = data_dir.join(format!("{DIR}.creating-{}", uuid::Uuid::new_v4().simple()));
        let made = (|| {
            let folder = Pinned::create(&staging, Kind::Dir)?;
            let db = Pinned::create(&staging.join(FILE), Kind::File)?;
            drop((db, folder));
            std::fs::rename(&staging, dir)
        })();
        if made.is_err() {
            // Only what this call made: an owner-only folder with at most an empty database.
            let _ = std::fs::remove_dir_all(&staging);
        }
        made
    }

    /// A store set aside by hand or by an earlier build of this branch (mcp-keys.untrusted-*).
    fn set_aside_store(data_dir: &Path) -> std::io::Result<Option<PathBuf>> {
        for entry in std::fs::read_dir(data_dir)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{DIR}.untrusted-"))
            {
                return Ok(Some(entry.path()));
            }
        }
        Ok(None)
    }

    /// The folder reads back as this host made it, its database is there, and every database
    /// or side file is owner-only (exact, or the one entry inherited from the folder);
    /// `Ok(Err(why))` when it is not.
    fn check(folder: &Pinned, dir: &Path) -> std::io::Result<Result<(), String>> {
        if folder.verdict()? != Verdict::Exact {
            return Ok(Err(format!(
                "the key store's permissions are not owner-only (the folder {} is not private \
                 to this user)",
                dir.display()
            )));
        }
        let path = dir.join(FILE);
        if !exists(&path)? {
            return Ok(Err(format!(
                "the key store is incomplete (the folder {} has no database)",
                dir.display()
            )));
        }
        let files = std::iter::once(path.clone())
            .chain(SIDE_FILES.iter().map(|suffix| side(&path, suffix)));
        for file in files {
            if !exists(&file)? {
                continue;
            }
            let Ok(pinned) = Pinned::open_readonly(&file, Kind::File) else {
                return Ok(Err(format!(
                    "the key store is not owner-only ({} is a junction, symlink or folder)",
                    file.display()
                )));
            };
            if pinned.verdict()? == Verdict::Other {
                return Ok(Err(format!(
                    "the key store's permissions are not owner-only ({} is not private to this \
                     user)",
                    file.display()
                )));
            }
        }
        Ok(Ok(()))
    }

    /// After SQLite's open: the pathnames still name the pinned folder and file.
    pub(super) fn still_pinned(pins: &Pins, dir: &Path, path: &Path) -> std::io::Result<()> {
        let folder = Pinned::open_readonly(dir, Kind::Dir)?;
        let db = Pinned::open_readonly(path, Kind::File)?;
        if !folder.same_object(&pins.0[1]) || !db.same_object(&pins.0[2]) {
            return Err(std::io::Error::other(
                "the keyed-outcome store changed while it was opened",
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) type Hook = Box<dyn FnMut(&Path)>;

    #[cfg(test)]
    thread_local! {
        /// Tests: runs on the opening thread after the checks, right before SQLite's open.
        pub(super) static BEFORE_SQLITE_OPEN: std::cell::RefCell<Option<Hook>> =
            const { std::cell::RefCell::new(None) };
    }

    #[cfg(test)]
    pub(super) fn before_sqlite_open(dir: &Path) {
        BEFORE_SQLITE_OPEN.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook(dir);
            }
        });
    }
}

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
mod tests {
    use super::*;
    use crate::api::ErrorCode;
    use serde_json::json;

    fn key(id: &str) -> Key {
        ("thread".into(), "thread.start".into(), id.into())
    }

    /// A domain like the ones P5-K and P5-M add: its own table, its own expiry.
    struct TestDomain;

    impl KeyDomain for TestDomain {
        fn schema(&self) -> &'static str {
            "CREATE TABLE IF NOT EXISTS test_receipts (
                key TEXT PRIMARY KEY, digest TEXT NOT NULL, state TEXT NOT NULL,
                expires_at INTEGER NOT NULL)"
        }
        fn prune(&self, db: &Connection, now_ms: i64) -> rusqlite::Result<usize> {
            db.execute(
                "DELETE FROM test_receipts WHERE state = 'done' AND expires_at <= ?1",
                params![now_ms],
            )
        }
    }

    static TEST_DOMAINS: &[&dyn KeyDomain] = &[&TestDomain];

    /// A domain whose prune always fails (a row that fails its own checks).
    struct BrokenDomain;

    impl KeyDomain for BrokenDomain {
        fn schema(&self) -> &'static str {
            "CREATE TABLE IF NOT EXISTS broken_receipts (key TEXT PRIMARY KEY)"
        }
        fn prune(&self, _: &Connection, _: i64) -> rusqlite::Result<usize> {
            Err(rusqlite::Error::InvalidQuery)
        }
        fn name(&self) -> &'static str {
            "broken"
        }
    }

    static WITH_BROKEN: &[&dyn KeyDomain] = &[&BrokenDomain, &TestDomain];

    /// P5-K merge-back review: one domain's failing prune neither stops the store from opening
    /// nor the MCP keys and the other domains from being pruned.
    #[test]
    fn a_failing_domain_prune_keeps_the_store_open_and_the_others_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open_with(dir.path(), 0, WITH_BROKEN).unwrap();
        let payload = json!({"a": 1});
        store
            .with_db(|db| {
                db.execute(
                    "INSERT INTO test_receipts VALUES ('old', 'd', 'done', 10)",
                    [],
                )
                .map(|_| ())
            })
            .unwrap();
        store.reserve(&key("k"), &payload, 0).unwrap();
        store
            .complete(&key("k"), &SurfaceResult::ok(json!({})), 0)
            .unwrap();
        assert_eq!(store.prune(KEY_LIFETIME_MS + 1).unwrap(), 2);
        drop(store);
        let reopened = KeyStore::open_with(dir.path(), KEY_LIFETIME_MS + 1, WITH_BROKEN);
        assert!(reopened.is_ok(), "the store still opens");
    }

    /// A domain gets its table at open, shares the connection, the salt (digests survive a
    /// reopen) and the one prune pass, which keeps its open rows.
    #[test]
    fn a_domain_shares_the_file_the_salt_and_the_prune() {
        let dir = tempfile::tempdir().unwrap();
        let payload = json!({"b": 1, "a": "secret"});
        let first = KeyStore::open_with(dir.path(), 0, TEST_DOMAINS).unwrap();
        let digest = first.digest(&payload);
        first
            .with_db(|db| {
                let tx = db.transaction()?;
                tx.execute(
                    "INSERT INTO test_receipts VALUES ('old', ?1, 'done', 10), ('open', ?1, 'admitting', 10), ('new', ?1, 'done', 172800000)",
                    params![digest],
                )?;
                tx.commit()
            })
            .unwrap();
        // An MCP key and the domain rows are pruned in one pass; the open row and the young
        // one stay.
        first.reserve(&key("k"), &payload, 0).unwrap();
        first
            .complete(&key("k"), &SurfaceResult::ok(json!({})), 0)
            .unwrap();
        assert_eq!(first.prune(KEY_LIFETIME_MS + 1).unwrap(), 2);
        drop(first);
        let reopened = KeyStore::open_with(dir.path(), 0, TEST_DOMAINS).unwrap();
        assert_eq!(
            reopened.digest(&json!({"a": "secret", "b": 1})),
            digest,
            "same salt, key order free"
        );
        let left: Vec<String> = reopened
            .with_db(|db| {
                let mut q = db.prepare("SELECT key FROM test_receipts ORDER BY key")?;
                q.query_map([], |r| r.get(0))?.collect()
            })
            .unwrap();
        assert_eq!(left, ["new", "open"]);
        assert_ne!(reopened.boot(), "", "a boot id per start");
    }

    /// P5-M review: a call that runs longer than the key lifetime is kept for a lifetime from
    /// its completion, so a retry after it replays instead of running again.
    #[test]
    fn a_long_call_is_kept_a_lifetime_from_its_completion() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let args = json!({"task": "long"});
        assert!(matches!(
            store.reserve(&key("long"), &args, 0).unwrap(),
            Found::Reserved
        ));
        let done_at = KEY_LIFETIME_MS + 60_000;
        store
            .complete(&key("long"), &SurfaceResult::ok(json!({"ran": 1})), done_at)
            .unwrap();
        // Past the reservation's day, within the completion's: still replayed (prune included).
        let later = done_at + 1;
        assert_eq!(store.prune(later).unwrap(), 0);
        assert!(matches!(
            store.reserve(&key("long"), &args, later).unwrap(),
            Found::Replay(_)
        ));
        // A day after the completion it expires as any completed key.
        assert_eq!(store.prune(done_at + KEY_LIFETIME_MS).unwrap(), 1);
        assert!(matches!(
            store
                .reserve(&key("long"), &args, done_at + KEY_LIFETIME_MS)
                .unwrap(),
            Found::Reserved
        ));
    }

    /// A domain settles the router's reservation inside its own transaction: it sees this
    /// start's running row, completes it with its record, and a rolled-back transaction leaves
    /// the key running (P5-M operations).
    #[test]
    fn a_domain_settles_the_key_in_its_own_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let args = json!({"task": "op"});
        let k = key_for("thread", "operation.start", "a");
        assert!(matches!(
            store.reserve(&k, &args, 0).unwrap(),
            Found::Reserved
        ));
        // Rolled back: nothing changes.
        store
            .with_db(|db| {
                let tx = db.transaction()?;
                let state = store.state_in(&tx, &k)?.expect("reserved");
                assert_eq!((state.state.as_str(), state.this_boot), ("running", true));
                store.complete_in(&tx, &k, &SurfaceResult::ok(json!({"done": 1})), 5)?;
                tx.rollback()
            })
            .unwrap();
        let running = store.with_db(|db| store.state_in(db, &k)).unwrap().unwrap();
        assert_eq!(running.state, "running");
        // Committed: completed with the transaction's expiry, replayed on a retry.
        store
            .with_db(|db| {
                let tx = db.transaction()?;
                store.complete_in(&tx, &k, &SurfaceResult::ok(json!({"done": 1})), 5)?;
                tx.commit()
            })
            .unwrap();
        let done = store.with_db(|db| store.state_in(db, &k)).unwrap().unwrap();
        assert_eq!(
            (done.state.as_str(), done.expires_at),
            ("completed", 5 + KEY_LIFETIME_MS)
        );
        assert!(matches!(
            store.reserve(&k, &args, 6).unwrap(),
            Found::Replay(_)
        ));
        // An admitted answer replays in this start; after a restart its outcome is unknown.
        let adm = key_for("thread", "operation.start", "adm");
        store.reserve(&adm, &args, 0).unwrap();
        store
            .with_db(|db| store.admit_in(db, &adm, &SurfaceResult::ok(json!({"accepted": 1}))))
            .unwrap();
        assert!(matches!(
            store.reserve(&adm, &args, 0).unwrap(),
            Found::Replay(_)
        ));
        assert!(
            store
                .with_db(|db| store.admit_in(db, &adm, &SurfaceResult::ok(json!({}))))
                .is_err(),
            "only a running row is admitted"
        );
        // Settled rows are never overwritten or dropped by a later settlement.
        assert!(store.with_db(|db| store.release_in(db, &adm)).is_ok());
        assert_eq!(
            store
                .with_db(|db| store.state_in(db, &adm))
                .unwrap()
                .unwrap()
                .state,
            "admitted",
            "release keeps an admitted row"
        );
        assert!(
            store
                .with_db(|db| store.complete_in(db, &k, &SurfaceResult::ok(json!({})), 9))
                .is_err(),
            "a completed row is not completed again"
        );
        let reopened = KeyStore::open(dir.path(), 0).unwrap();
        assert!(matches!(
            reopened.reserve(&adm, &args, 0).unwrap(),
            Found::Unknown
        ));
        // A restarted domain marks the orphan unknown in its own transaction, once.
        assert!(
            reopened
                .with_db(|db| reopened.orphan_unknown_in(db, &adm))
                .unwrap()
        );
        assert_eq!(
            reopened
                .with_db(|db| reopened.state_in(db, &adm))
                .unwrap()
                .unwrap()
                .state,
            "unknown"
        );
        assert!(
            !reopened
                .with_db(|db| reopened.orphan_unknown_in(db, &adm))
                .unwrap()
        );
        // Unknown and release in a transaction act on this start's running row only.
        let u = key_for("thread", "operation.start", "u");
        store.reserve(&u, &args, 0).unwrap();
        store.with_db(|db| store.unknown_in(db, &u)).unwrap();
        assert!(matches!(
            store.reserve(&u, &args, 0).unwrap(),
            Found::Unknown
        ));
        let r = key_for("thread", "operation.start", "r");
        store.reserve(&r, &args, 0).unwrap();
        store.with_db(|db| store.release_in(db, &r)).unwrap();
        assert!(matches!(
            store.reserve(&r, &args, 0).unwrap(),
            Found::Reserved
        ));
    }

    #[test]
    fn outcomes_replay_after_reopen_and_unfinished_calls_are_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let args = json!({"task": "secret-task-text", "clientRequestId": "a"});
        let refusal = SurfaceResult::err(ErrorCode::FailedPrecondition, "not_empty", "x", false);
        {
            let store = KeyStore::open(dir.path(), 0).unwrap();
            assert!(matches!(
                store.reserve(&key("a"), &args, 0).unwrap(),
                Found::Reserved
            ));
            store.complete(&key("a"), &refusal, 0).unwrap();
            // Reserved, never answered: the host "stops" mid-call.
            assert!(matches!(
                store.reserve(&key("b"), &args, 0).unwrap(),
                Found::Reserved
            ));
            assert!(matches!(
                store.reserve(&key("c"), &args, 0).unwrap(),
                Found::Reserved
            ));
            store.release(&key("c")).unwrap();
            let large = SurfaceResult::ok(json!("x".repeat(MAX_RESULT_BYTES)));
            assert!(matches!(
                store.reserve(&key("d"), &args, 0).unwrap(),
                Found::Reserved
            ));
            store.complete(&key("d"), &large, 0).unwrap();
        }
        let store = KeyStore::open(dir.path(), 1).unwrap();
        match store.reserve(&key("a"), &args, 1).unwrap() {
            Found::Replay(result) => assert_eq!(*result, refusal),
            _ => panic!("not replayed"),
        }
        assert!(matches!(
            store
                .reserve(&key("a"), &json!({"task": "other"}), 1)
                .unwrap(),
            Found::Mismatch
        ));
        assert!(matches!(
            store.reserve(&key("b"), &args, 1).unwrap(),
            Found::Unknown
        ));
        assert!(matches!(
            store.reserve(&key("c"), &args, 1).unwrap(),
            Found::Reserved
        ));
        assert!(matches!(
            store.reserve(&key("d"), &args, 1).unwrap(),
            Found::Unknown
        ));
        // Past the lifetime the key is free again.
        assert!(matches!(
            store
                .reserve(&key("a"), &args, KEY_LIFETIME_MS + 1)
                .unwrap(),
            Found::Reserved
        ));
    }

    /// Review P1: a call a stopped host never settled stays unknown past the key lifetime
    /// (never run again); review P2: the same arguments in another key order replay.
    #[test]
    fn unsettled_rows_outlive_the_lifetime_and_key_order_does_not_matter() {
        let dir = tempfile::tempdir().unwrap();
        let ordered = json!({"a": 1, "b": {"x": 1, "y": [ {"p": 1, "q": 2} ]}});
        let reordered: Value =
            serde_json::from_str(r#"{"b": {"y": [ {"q": 2, "p": 1} ], "x": 1}, "a": 1}"#).unwrap();
        let ok = SurfaceResult::ok(json!({"done": true}));
        {
            let store = KeyStore::open(dir.path(), 0).unwrap();
            assert!(matches!(
                store.reserve(&key("run"), &ordered, 0).unwrap(),
                Found::Reserved
            ));
            assert!(matches!(
                store.reserve(&key("unsure"), &ordered, 0).unwrap(),
                Found::Reserved
            ));
            store.unknown(&key("unsure")).unwrap();
            assert!(matches!(
                store.reserve(&key("done"), &ordered, 0).unwrap(),
                Found::Reserved
            ));
            store.complete(&key("done"), &ok, 0).unwrap();
            // A completion whose running row is gone is not kept.
            assert!(store.complete(&key("never-reserved"), &ok, 0).is_err());
        }
        let later = KEY_LIFETIME_MS * 3;
        let store = KeyStore::open(dir.path(), later).unwrap();
        assert!(matches!(
            store.reserve(&key("run"), &ordered, later).unwrap(),
            Found::Unknown
        ));
        assert!(matches!(
            store.reserve(&key("unsure"), &ordered, later).unwrap(),
            Found::Unknown
        ));
        let fresh = tempfile::tempdir().unwrap();
        let store = KeyStore::open(fresh.path(), 0).unwrap();
        store.reserve(&key("o"), &ordered, 0).unwrap();
        store.complete(&key("o"), &ok, 0).unwrap();
        assert!(matches!(
            store.reserve(&key("o"), &reordered, 0).unwrap(),
            Found::Replay(_)
        ));
    }

    #[test]
    fn the_file_is_private_and_holds_no_raw_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let args = json!({"answer": "sk-VERY-SECRET-VALUE"});
        store.reserve(&key("s"), &args, 0).unwrap();
        store.release(&key("s")).unwrap();
        store.reserve(&key("t"), &args, 0).unwrap();
        // Checked while the store is open: SQLite may remove the -wal when the last connection
        // closes (review r4 P2).
        let wal = dir.path().join(DIR).join("mcp-keys.sqlite-wal");
        assert!(wal.exists(), "WAL mode keeps a -wal file while open");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&wal).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        drop(store);
        let mut bytes = Vec::new();
        for name in [FILE, "mcp-keys.sqlite-wal"] {
            if let Ok(b) = std::fs::read(dir.path().join(DIR).join(name)) {
                bytes.extend(b);
            }
        }
        let hay = String::from_utf8_lossy(&bytes);
        assert!(
            !hay.contains("sk-VERY-SECRET-VALUE"),
            "raw arguments on disk"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let folder = std::fs::metadata(dir.path().join(DIR))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(folder & 0o777, 0o700);
            let mode = std::fs::metadata(dir.path().join(DIR).join(FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
            if let Ok(meta) = std::fs::metadata(dir.path().join("mcp-keys.sqlite-wal")) {
                assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            }
        }
    }

    #[test]
    fn mcp_keys_enables_incremental_auto_vacuum_and_checkpoints_wal() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let db_path = dir.path().join(DIR).join(FILE);

        {
            let db = store.db.lock().expect("mcp keys");
            let auto_vacuum: i64 = db
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .unwrap();
            assert_eq!(
                auto_vacuum, 2,
                "expected mcp-keys.sqlite auto_vacuum = INCREMENTAL (2)"
            );
            let journal_mode: String = db
                .pragma_query_value(None, "journal_mode", |r| r.get(0))
                .unwrap();
            assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
            let autocheckpoint: i64 = db
                .pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))
                .unwrap();
            assert_eq!(autocheckpoint, SQLITE_WAL_AUTOCHECKPOINT_PAGES as i64);
        }

        let payload = SurfaceResult::ok(json!({"blob": "k".repeat(8192)}));
        let args = json!({"op": "hygiene"});
        for i in 0..32 {
            let k = key(&format!("hygiene-{i}"));
            let ts = if i < 24 { 0 } else { 10 };
            assert!(matches!(
                store.reserve(&k, &args, ts).unwrap(),
                Found::Reserved
            ));
            store.complete(&k, &payload, ts).unwrap();
        }

        // Delete the 24 older completed keys directly to observe freelist reclamation cleanly.
        {
            let db = store.db.lock().expect("mcp keys");
            let deleted = db
                .execute(
                    "DELETE FROM mcp_keys WHERE state = 'completed' AND expires_at <= ?1",
                    params![KEY_LIFETIME_MS],
                )
                .unwrap();
            assert_eq!(deleted, 24);
        }

        let freelist_before: i64 = {
            let db = store.db.lock().expect("mcp keys");
            db.pragma_query_value(None, "freelist_count", |r| r.get(0))
                .unwrap()
        };
        assert!(
            freelist_before > 20,
            "expected > 20 freelist pages before vacuum, got {freelist_before}"
        );

        // Concurrent reader transaction must not block maintenance.
        {
            let reader = Connection::open(&db_path).unwrap();
            reader.execute_batch("BEGIN DEFERRED;").unwrap();
            let _: i64 = reader
                .query_row("SELECT COUNT(*) FROM mcp_keys", [], |r| r.get(0))
                .unwrap();
            store.maintain(true);
            reader.execute_batch("COMMIT;").unwrap();
        }

        store.maintain(true);

        let freelist_after: i64 = {
            let db = store.db.lock().expect("mcp keys");
            db.pragma_query_value(None, "freelist_count", |r| r.get(0))
                .unwrap()
        };
        assert!(
            freelist_before - freelist_after >= 20,
            "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
        );

        let wal_path = dir.path().join(DIR).join("mcp-keys.sqlite-wal");
        if wal_path.exists() {
            assert_eq!(
                std::fs::metadata(&wal_path).unwrap().len(),
                0,
                "expected mcp-keys.sqlite-wal to be truncated to 0 bytes after maintenance"
            );
        }

        // Remaining 8 keys still replay cleanly.
        for i in 24..32 {
            let k = key(&format!("hygiene-{i}"));
            assert!(matches!(
                store.reserve(&k, &args, KEY_LIFETIME_MS + 1).unwrap(),
                Found::Replay(_)
            ));
        }
    }

    #[test]
    fn mcp_keys_migrates_legacy_auto_vacuum_none_to_incremental_and_preserves_records() {
        let dir = tempfile::tempdir().unwrap();
        let keys_dir = dir.path().join(DIR);
        let db_path = keys_dir.join(FILE);
        #[cfg(not(windows))]
        {
            private_dir(&keys_dir).unwrap();
            private_file(&db_path).unwrap();
        }
        // Windows: the folder and file as this host makes them (owner-only, exact descriptor).
        #[cfg(windows)]
        {
            use goat2_host_kit::owner_acl::{Kind, Pinned};
            let folder = Pinned::create(&keys_dir, Kind::Dir).unwrap();
            drop((Pinned::create(&db_path, Kind::File).unwrap(), folder));
        }

        let args = json!({"legacy": "keep-me"});
        let expected_outcome = SurfaceResult::ok(json!({"replayed": true}));
        let salt = vec![42u8; 32];
        let digest = {
            use sha2::Digest;
            let mut h = sha2::Sha256::new();
            h.update(&salt);
            h.update(canonical(&args).to_string().as_bytes());
            h.finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        {
            let legacy = Connection::open(&db_path).unwrap();
            legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
            legacy
                .execute_batch(
                    "CREATE TABLE meta (name TEXT PRIMARY KEY, value BLOB NOT NULL);
                     CREATE TABLE mcp_keys (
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
                )
                .unwrap();
            legacy
                .execute(
                    "INSERT INTO meta (name, value) VALUES ('salt', ?1)",
                    params![salt],
                )
                .unwrap();
            legacy
                .execute(
                    "INSERT INTO mcp_keys (thread_id, path, client_request_id, args_digest, state, boot, result, expires_at)
                     VALUES ('thread', 'thread.start', 'legacy-k', ?1, 'completed', 'old-boot', ?2, ?3)",
                    params![
                        digest,
                        serde_json::to_string(&expected_outcome).unwrap(),
                        KEY_LIFETIME_MS * 2
                    ],
                )
                .unwrap();
            let mode: i64 = legacy
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .unwrap();
            assert_eq!(mode, 0);
        }

        let store = KeyStore::open(dir.path(), 1).unwrap();
        {
            let db = store.db.lock().expect("mcp keys");
            let mode: i64 = db
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .unwrap();
            assert_eq!(
                mode, 2,
                "legacy mcp-keys.sqlite should migrate to INCREMENTAL (2)"
            );
        }
        match store.reserve(&key("legacy-k"), &args, 1).unwrap() {
            Found::Replay(res) => assert_eq!(*res, expected_outcome),
            _ => panic!("expected legacy completed MCP key to replay after migration"),
        }
    }
}

/// Windows: durable keys behind a verified owner-only ACL (GOAT 2 Windows lane).
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use goat2_host_kit::owner_acl::is_owner_only;
    use serde_json::json;

    fn key(id: &str) -> Key {
        ("thread".into(), "thread.start".into(), id.into())
    }

    fn icacls(path: &Path, args: &[&str]) {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let out = std::process::Command::new("icacls")
            .no_console_window()
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?} failed");
    }

    fn junction(link: &Path, target: &Path) {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let out = std::process::Command::new("cmd")
            .no_console_window()
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
    }

    /// This user's SID (S-1-5-21-...), read with whoami.
    fn user_sid() -> String {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let out = std::process::Command::new("whoami")
            .no_console_window()
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        text.trim()
            .rsplit(',')
            .next()
            .unwrap()
            .trim_matches('"')
            .to_string()
    }

    fn untrusted_folders(data: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(data)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("mcp-keys.untrusted-")
            })
            .collect()
    }

    /// A completed key ("done") and an unsettled one ("open", a call a stopped host never
    /// answered), written by an earlier start.
    fn write_outcomes(data: &Path) -> (Value, SurfaceResult, i64) {
        let args = json!({"task": "t", "clientRequestId": "done"});
        let ok = SurfaceResult::ok(json!({"threadId": "t1"}));
        let t0 = now_ms();
        let handle = open_handle(Some(data.to_path_buf()));
        let store = handle.durable().expect("durable keys on Windows");
        assert!(matches!(
            store.reserve(&key("done"), &args, t0).unwrap(),
            Found::Reserved
        ));
        store.complete(&key("done"), &ok, t0).unwrap();
        assert!(matches!(
            store.reserve(&key("open"), &args, t0).unwrap(),
            Found::Reserved
        ));
        (args, ok, t0)
    }

    /// The earlier start's outcomes are all still there: the completed key replays, the
    /// unsettled one is unknown (never run again).
    fn assert_outcomes_kept(data: &Path, args: &Value, ok: &SurfaceResult, t0: i64) {
        let handle = open_handle(Some(data.to_path_buf()));
        let store = handle.durable().expect("durable keys once private again");
        match store.reserve(&key("done"), args, t0 + 1).unwrap() {
            Found::Replay(result) => assert_eq!(&*result, ok),
            _ => panic!("the completed key would run again"),
        }
        assert!(matches!(
            store.reserve(&key("open"), args, t0 + 1).unwrap(),
            Found::Unknown
        ));
    }

    /// Refused: keyed calls cannot run (no store), and nothing was renamed, reset or created.
    fn assert_fails_closed(data: &Path) {
        for _ in 0..2 {
            let handle = open_handle(Some(data.to_path_buf()));
            assert!(
                matches!(handle.0, Keys::Unavailable),
                "keyed calls accepted"
            );
        }
        assert!(
            untrusted_folders(data).is_empty(),
            "the store was set aside"
        );
    }

    /// R2 P1: an existing store whose folder permissions changed (backup/restore, a permissions
    /// change) fails closed: keyed calls are refused and nothing is set aside, reset or
    /// reused, so no completed or unsettled clientRequestId can run as new; the store stays on
    /// disk until a person resets it on purpose (decision (b)).
    #[test]
    fn a_changed_folder_acl_fails_closed() {
        let data = tempfile::tempdir().unwrap();
        write_outcomes(data.path());
        let dir = data.path().join(DIR);
        icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        assert_fails_closed(data.path());
        assert!(dir.join(FILE).exists(), "the store was removed");
    }

    /// R2 P1 (and R1 P1-2): a leftover rollback journal with its own protected, permissive DACL
    /// fails closed before SQLite opens (or replays) anything; the store is kept on disk.
    #[test]
    fn a_permissive_leftover_journal_fails_closed() {
        let data = tempfile::tempdir().unwrap();
        write_outcomes(data.path());
        let journal = data.path().join(DIR).join(format!("{FILE}-journal"));
        std::fs::write(&journal, b"").unwrap();
        let me = format!("*{}:F", user_sid());
        icacls(
            &journal,
            &["/inheritance:r", "/grant:r", "*S-1-1-0:F", "/grant:r", &me],
        );
        assert!(!is_owner_only(&journal).unwrap());
        assert_fails_closed(data.path());
        assert!(journal.exists(), "the journal was moved or replayed away");
        assert!(data.path().join(DIR).join(FILE).exists());
    }

    /// Coordinator decision (b) after R2: the refusal tells the person only how to reset (quit,
    /// move the store folders out, start again; outcomes not carried over), never to restore
    /// permissions and retry (a foreign handle opened while the store was permissive survives
    /// an ACL change). Once both folders are moved away, the next open makes a fresh owner-only
    /// store.
    #[test]
    fn a_refused_store_says_how_to_reset_and_a_reset_starts_fresh() {
        let data = tempfile::tempdir().unwrap();
        let (args, _, t0) = write_outcomes(data.path());
        let dir = data.path().join(DIR);
        icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        let untrusted = data.path().join(format!("{DIR}.untrusted-1-0"));
        std::fs::create_dir(&untrusted).unwrap();
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        assert!(matches!(handle.0, Keys::Unavailable));
        let reason = reason.expect("a reason");
        let lower = reason.to_lowercase();
        for needed in [
            "not owner-only",
            "will not open it",
            "quit goat",
            "mcp-keys.untrusted-",
            "mcp-keys.refused",
            "out of the data folder",
            "not carried over",
        ] {
            assert!(lower.contains(needed), "missing {needed:?}: {reason}");
        }
        for banned in ["restore", "retry", "try again"] {
            assert!(!lower.contains(banned), "recommends {banned:?}: {reason}");
        }
        // The reset the text describes: all three moved out of the data folder.
        let away = tempfile::tempdir().unwrap();
        std::fs::rename(&dir, away.path().join(DIR)).unwrap();
        std::fs::rename(&untrusted, away.path().join("untrusted")).unwrap();
        std::fs::rename(marker(data.path()), away.path().join("refused")).unwrap();
        let handle = open_handle(Some(data.path().to_path_buf()));
        let store = handle.durable().expect("a fresh store after the reset");
        assert!(is_owner_only(&dir).unwrap() && is_owner_only(&dir.join(FILE)).unwrap());
        assert!(matches!(
            store.reserve(&key("done"), &args, t0 + 1).unwrap(),
            Found::Reserved
        ));
    }
    fn marker(data: &Path) -> PathBuf {
        data.join(format!("{DIR}.refused"))
    }

    /// Coordinator decision (b) + refusal marker: the first refusal writes an owner-only
    /// mcp-keys.refused; while it exists the store stays refused even after its ACL reads exact
    /// again (handles opened while it was permissive may survive). Reset = move mcp-keys, any
    /// mcp-keys.untrusted-* and mcp-keys.refused out of the data folder: the next open makes a
    /// fresh owner-only store.
    #[test]
    fn a_refusal_is_recorded_and_holds_after_the_acl_is_exact_again() {
        let data = tempfile::tempdir().unwrap();
        let (args, _, t0) = write_outcomes(data.path());
        let dir = data.path().join(DIR);
        icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        let (handle, _) = open_handle_explained(Some(data.path().to_path_buf()));
        assert!(matches!(handle.0, Keys::Unavailable));
        let mark = marker(data.path());
        assert!(mark.exists(), "the refusal was not recorded");
        assert!(
            is_owner_only(&mark).unwrap(),
            "the marker is not owner-only"
        );
        // Someone makes the ACL exact again outside GOAT.
        icacls(&dir, &["/remove:g", "*S-1-1-0"]);
        assert!(is_owner_only(&dir).unwrap());
        for _ in 0..2 {
            let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
            assert!(
                matches!(handle.0, Keys::Unavailable),
                "reopened after the ACL fix"
            );
            assert!(reason.unwrap().contains("mcp-keys.refused"));
        }
        // The reset: all three moved out of the data folder.
        let away = tempfile::tempdir().unwrap();
        std::fs::rename(&dir, away.path().join(DIR)).unwrap();
        std::fs::rename(&mark, away.path().join("refused")).unwrap();
        let handle = open_handle(Some(data.path().to_path_buf()));
        let store = handle.durable().expect("a fresh store after the reset");
        assert!(is_owner_only(&dir).unwrap() && is_owner_only(&dir.join(FILE)).unwrap());
        assert!(matches!(
            store.reserve(&key("done"), &args, t0 + 1).unwrap(),
            Found::Reserved
        ));
    }

    /// A marker with no mcp-keys folder is still a refusal (the folder may have been moved
    /// while the marker stayed): nothing is created and the reason names the marker.
    #[test]
    fn a_marker_without_a_store_still_refuses() {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(marker(data.path()), b"").unwrap();
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        assert!(matches!(handle.0, Keys::Unavailable), "a store was opened");
        assert!(reason.unwrap().contains("mcp-keys.refused"));
        assert!(!data.path().join(DIR).exists(), "an empty store was made");
    }

    /// When the marker cannot be written (here: this user may not add files to the data
    /// folder), the store is still refused for this run and the reason says the refusal was
    /// not recorded.
    #[test]
    fn a_refusal_that_cannot_be_recorded_still_refuses_and_says_so() {
        let data = tempfile::tempdir().unwrap();
        write_outcomes(data.path());
        icacls(&data.path().join(DIR), &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        let deny = format!("*{}:(WD)", user_sid());
        icacls(data.path(), &["/deny", &deny]);
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        icacls(data.path(), &["/remove:d", &format!("*{}", user_sid())]);
        assert!(matches!(handle.0, Keys::Unavailable));
        let reason = reason.unwrap();
        assert!(reason.contains("could not be recorded"), "{reason}");
        assert!(!marker(data.path()).exists());
    }

    /// R2 P1: a junction where the database file should be fails closed; its target is never
    /// opened as the store.
    #[test]
    fn a_junction_in_place_of_the_file_fails_closed() {
        let data = tempfile::tempdir().unwrap();
        write_outcomes(data.path());
        let dir = data.path().join(DIR);
        let elsewhere = data.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::rename(dir.join(FILE), data.path().join("moved.sqlite")).unwrap();
        junction(&dir.join(FILE), &elsewhere);
        assert_fails_closed(data.path());
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
    }

    /// R2 P1 (interrupted): a store folder without its database (reset by hand, or made by
    /// something other than this host, which creates folder and file before the folder gets
    /// its name) fails closed.
    #[test]
    fn a_folder_without_its_database_fails_closed() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join(DIR);
        drop(
            goat2_host_kit::owner_acl::Pinned::create(&dir, goat2_host_kit::owner_acl::Kind::Dir)
                .unwrap(),
        );
        assert_fails_closed(data.path());
        assert!(!dir.join(FILE).exists(), "a fresh database was made");
    }

    /// R2 P1 (interrupted): a store that was set aside (mcp-keys.untrusted-*, by an earlier
    /// build of this branch or by hand) and not replaced fails closed: the next start does not
    /// begin empty.
    #[test]
    fn a_set_aside_store_without_a_replacement_fails_closed() {
        let data = tempfile::tempdir().unwrap();
        write_outcomes(data.path());
        std::fs::rename(
            data.path().join(DIR),
            data.path().join(format!("{DIR}.untrusted-1-0")),
        )
        .unwrap();
        for _ in 0..2 {
            let handle = open_handle(Some(data.path().to_path_buf()));
            assert!(
                matches!(handle.0, Keys::Unavailable),
                "keyed calls accepted"
            );
        }
        assert!(!data.path().join(DIR).exists(), "an empty store was made");
    }

    /// A first creation that was interrupted leaves only a staging folder (the store never had
    /// a name, so it held no outcome): the next start creates the store.
    #[test]
    fn an_interrupted_first_creation_starts_the_store() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join(format!("{DIR}.creating-left"))).unwrap();
        let handle = open_handle(Some(data.path().to_path_buf()));
        handle.durable().expect("durable keys on Windows");
        assert!(is_owner_only(&data.path().join(DIR).join(FILE)).unwrap());
    }

    /// The folder this host made is reused on the next start (the outcomes replay), and a
    /// leftover journal that inherited the folder's entry is secured too.
    #[test]
    fn the_hosts_own_folder_is_reused_and_its_side_files_secured() {
        let data = tempfile::tempdir().unwrap();
        let (args, ok, t0) = write_outcomes(data.path());
        let journal = data.path().join(DIR).join(format!("{FILE}-journal"));
        std::fs::write(&journal, b"").unwrap();
        assert_outcomes_kept(data.path(), &args, &ok, t0);
        assert!(untrusted_folders(data.path()).is_empty());
        assert!(is_owner_only(&journal).unwrap());
    }

    /// R1 P1-1: the data dir itself must not be a junction (its target is not what was checked).
    #[test]
    fn a_data_dir_that_is_a_junction_leaves_keys_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = root.path().join("data");
        junction(&link, &target);
        let handle = open_handle(Some(link));
        assert!(matches!(handle.0, Keys::Unavailable), "junction accepted");
        assert!(
            !target.join(DIR).exists(),
            "store made through the junction"
        );
    }

    /// Privacy that cannot be verified fails closed: a keys folder that is a junction to another
    /// folder, or a file where the folder should be, leaves keyed calls refused.
    #[test]
    fn an_unverifiable_folder_leaves_keys_unavailable() {
        let data = tempfile::tempdir().unwrap();
        let elsewhere = data.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        junction(&data.path().join(DIR), &elsewhere);
        let handle = open_handle(Some(data.path().to_path_buf()));
        assert!(matches!(handle.0, Keys::Unavailable), "junction accepted");
        assert!(
            !elsewhere.join(FILE).exists(),
            "store written through the junction"
        );

        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join(DIR), b"not a folder").unwrap();
        let handle = open_handle(Some(data.path().to_path_buf()));
        assert!(
            matches!(handle.0, Keys::Unavailable),
            "a file accepted as the folder"
        );
    }

    /// R1 P1-1: while the store is open the verified data dir, folder and file cannot be
    /// renamed or deleted (so not replaced by a junction either).
    #[test]
    fn the_verified_objects_cannot_be_moved_while_the_store_is_open() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let handle = open_handle(Some(data.clone()));
        handle.durable().expect("durable keys on Windows");
        let dir = data.join(DIR);
        let file = dir.join(FILE);
        assert!(std::fs::rename(&file, dir.join("moved.sqlite")).is_err());
        assert!(std::fs::remove_file(&file).is_err());
        assert!(std::fs::rename(&dir, data.join("moved")).is_err());
        assert!(std::fs::rename(&data, root.path().join("moved-data")).is_err());
        drop(handle);
        // Control: once the store is closed the folder moves (the refusals came from its handles).
        std::fs::rename(&dir, data.join("moved")).unwrap();
    }

    /// R1 P1-1: between the checks and SQLite's open (a test hook runs there), the verified data
    /// dir, folder and file cannot be renamed or deleted, so no junction or other file can take
    /// their place; SQLite opens the verified file.
    #[test]
    fn nothing_can_be_swapped_between_the_check_and_sqlites_open() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let moved = root.path().join("moved");
        let attempts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = attempts.clone();
        windows::BEFORE_SQLITE_OPEN.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |dir: &Path| {
                let file = dir.join(FILE);
                let mut seen = seen.borrow_mut();
                seen.push((
                    "rename file",
                    std::fs::rename(&file, dir.join("swapped")).is_ok(),
                ));
                seen.push(("delete file", std::fs::remove_file(&file).is_ok()));
                seen.push(("rename folder", std::fs::rename(dir, &moved).is_ok()));
                seen.push((
                    "rename data dir",
                    std::fs::rename(dir.parent().unwrap(), &moved).is_ok(),
                ));
            }));
        });
        let handle = open_handle(Some(data.clone()));
        windows::BEFORE_SQLITE_OPEN.with(|hook| hook.borrow_mut().take());
        let attempts = attempts.borrow().clone();
        assert_eq!(attempts.len(), 4, "the hook ran");
        for (what, done) in attempts {
            assert!(!done, "{what} succeeded between the check and the open");
        }
        let store = handle.durable().expect("durable keys on Windows");
        store
            .reserve(&key("s"), &json!({"x": 1}), now_ms())
            .unwrap();
        assert!(is_owner_only(&data.join(DIR).join(FILE)).unwrap());
    }

    /// A keyed outcome survives a host restart on Windows (it was kept in memory only).
    #[test]
    fn a_keyed_outcome_survives_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let args = json!({"task": "t", "clientRequestId": "a"});
        let ok = SurfaceResult::ok(json!({"threadId": "t1"}));
        // open_handle prunes against the real clock, so the calls use it too.
        let t0 = now_ms();
        {
            let handle = open_handle(Some(data.path().to_path_buf()));
            let store = handle.durable().expect("durable keys on Windows");
            assert!(matches!(
                store.reserve(&key("a"), &args, t0).unwrap(),
                Found::Reserved
            ));
            store.complete(&key("a"), &ok, t0).unwrap();
            assert!(matches!(
                store.reserve(&key("b"), &args, t0).unwrap(),
                Found::Reserved
            ));
        }
        let handle = open_handle(Some(data.path().to_path_buf()));
        let store = handle.durable().expect("durable keys on Windows");
        match store.reserve(&key("a"), &args, t0 + 1).unwrap() {
            Found::Replay(result) => assert_eq!(*result, ok),
            _ => panic!("not replayed after restart"),
        }
        assert!(matches!(
            store.reserve(&key("b"), &args, t0 + 1).unwrap(),
            Found::Unknown
        ));
    }

    /// Writes the exact owner-only descriptor on `path` without reading the old one (icacls and
    /// SetNamedSecurityInfo need READ_CONTROL, which the test denies): a handle opened with
    /// WRITE_DAC | WRITE_OWNER only, then SetKernelObjectSecurity, through PowerShell so the
    /// test does not use the module it checks.
    fn write_exact_acl_blind(path: &Path) {
        let script = r#"
param([string]$Path, [string]$Sid)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class BlindAcl {
  [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string s, uint r, out IntPtr sd, IntPtr n);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern IntPtr CreateFileW(string n, uint a, uint s, IntPtr sa, uint c, uint f, IntPtr t);
  [DllImport("advapi32.dll", SetLastError = true)]
  static extern bool SetKernelObjectSecurity(IntPtr h, uint info, IntPtr sd);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  public static int Set(string path, string sddl) {
    IntPtr sd; if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, out sd, IntPtr.Zero)) return -1;
    IntPtr h = CreateFileW(path, 0x00040000u | 0x00080000u, 7, IntPtr.Zero, 3, 0x02000000u | 0x00200000u, IntPtr.Zero);
    if (h == new IntPtr(-1)) return -2;
    bool ok = SetKernelObjectSecurity(h, 0x80000000u | 0x4u | 0x1u, sd);
    CloseHandle(h); return ok ? 0 : Marshal.GetLastWin32Error();
  }
}
'@
exit [BlindAcl]::Set($Path, "O:${Sid}D:P(A;OICI;FA;;;${Sid})")
"#;
        // Closed before PowerShell reads it (an open NamedTempFile is not shared); removed on drop.
        let file = tempfile::Builder::new()
            .suffix(".ps1")
            .tempfile()
            .unwrap()
            .into_temp_path();
        std::fs::write(&file, script).unwrap();
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let out = std::process::Command::new("powershell")
            .no_console_window()
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&file)
            .arg(path)
            .arg(user_sid())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "blind ACL write failed: {:?} {} {}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Last reopen (marker delta check P1): an existing mcp-keys folder that cannot even be
    /// opened or read (READ_CONTROL denied, including to the owner through OWNER RIGHTS, or
    /// FILE_READ_DATA denied) is refused through record_refusal: the marker is written and the
    /// reason names the underlying error. Once the ACL is exact again it stays refused.
    #[test]
    fn an_unreadable_store_folder_is_refused_and_recorded() {
        let me = user_sid();
        for (deny, owner_rights) in [("(RC)", true), ("(RD)", false)] {
            let data = tempfile::tempdir().unwrap();
            write_outcomes(data.path());
            let dir = data.path().join(DIR);
            icacls(&dir, &["/deny", &format!("*{me}:{deny}")]);
            if owner_rights {
                icacls(&dir, &["/deny", &format!("*S-1-3-4:{deny}")]);
            }
            // Does the deny bind the store's own open (FILE_FLAG_BACKUP_SEMANTICS)? An account
            // with backup privilege (an elevated CI runner) still opens the folder, and then
            // the store is refused by its non-exact ACL instead of by the open error.
            let denied = goat2_host_kit::owner_acl::Pinned::open_readonly(
                &dir,
                goat2_host_kit::owner_acl::Kind::Dir,
            )
            .is_err();
            let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
            let reason = reason.unwrap_or_default();
            // Restore an exact ACL before asserting, so a failure leaks no deny entry.
            write_exact_acl_blind(&dir);
            assert!(matches!(handle.0, Keys::Unavailable), "{deny}: opened");
            assert!(
                marker(data.path()).exists(),
                "{deny}: refusal not recorded: {reason}"
            );
            let expected = if denied {
                "could not be opened or checked"
            } else {
                "not owner-only"
            };
            assert!(
                reason.contains(expected),
                "{deny} (denied={denied}): {reason}"
            );
            if denied {
                assert!(reason.contains("os error 5"), "{deny}: {reason}");
            }
            assert!(is_owner_only(&dir).unwrap(), "{deny}: ACL not exact again");
            let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
            assert!(matches!(handle.0, Keys::Unavailable), "{deny}: reopened");
            assert!(reason.unwrap().contains("mcp-keys.refused"));
        }
    }
}
