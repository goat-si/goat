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
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::api::SurfaceResult;

/// v1 `KEY_LIFETIME_HOURS`: completed keys live at least this long.
pub(crate) const KEY_LIFETIME_MS: i64 = 24 * 60 * 60 * 1000;
const DIR: &str = "mcp-keys";
const FILE: &str = "mcp-keys.sqlite";
/// The largest result kept for a replay (the store's own inline bound,
/// goat2_contracts::limits::BLOB_THRESHOLD_BYTES); a larger outcome replays as unknown.
pub(crate) const MAX_RESULT_BYTES: usize = goat2_contracts::limits::BLOB_THRESHOLD_BYTES;

/// (thread id, path, clientRequestId): keys are per calling thread, as the memory map was.
pub(crate) type Key = (String, String, String);

/// The key the MCP router reserves for a keyed call: what a domain that settles its own key
/// ([crate::api::McpHost::settles_own_key]) passes to the *_in functions.
pub(crate) fn key_for(thread_id: &str, path: &str, client_request_id: &str) -> Key {
    (
        thread_id.to_owned(),
        path.to_owned(),
        client_request_id.to_owned(),
    )
}

/// A key's row as a domain sees it ([KeyStore::state_in]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyState {
    /// running | admitted | completed | unknown
    pub state: String,
    /// Reserved by this host start (a running row from another start is an unknown outcome).
    pub this_boot: bool,
    pub expires_at: i64,
}

pub(crate) enum Found {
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
pub(crate) trait KeyDomain: Sync {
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
    &super::key_domains::merge_back::DOMAIN,
    &super::key_domains::operation_cancel::DOMAIN,
];

/// The host's keyed-record store, opened once per host start ([open_handle]) and shared by the
/// MCP router and the host's commands.
#[derive(Clone)]
pub struct KeysHandle(pub(crate) Keys);

#[derive(Clone)]
#[cfg_attr(windows, allow(dead_code))]
pub(crate) enum Keys {
    /// A host without a data dir (tests), or Windows: this start only.
    Memory,
    Durable(Arc<KeyStore>),
    /// The data dir's store could not be opened privately: keyed calls are refused (nothing
    /// runs), never run unrecorded (review P1).
    Unavailable,
}

impl KeysHandle {
    /// The durable store, if this host has one (not on Windows, not without a data dir, not
    /// when it could not be opened privately).
    pub(crate) fn durable(&self) -> Option<&Arc<KeyStore>> {
        match &self.0 {
            Keys::Durable(store) => Some(store),
            Keys::Memory | Keys::Unavailable => None,
        }
    }
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Open the keyed-record store under `data_dir` and prune it hourly. Never logs a row.
pub(crate) fn open_handle(data_dir: Option<PathBuf>) -> KeysHandle {
    let Some(dir) = data_dir else {
        return KeysHandle(Keys::Memory);
    };
    // Windows: a reopened folder can keep explicit grants for other accounts that the staging
    // helper does not remove, so keyed outcomes stay in memory for this start, as before
    // (lane E decision; gap: durable MCP keys on Windows need a verified ACL check).
    #[cfg(windows)]
    {
        let _ = dir;
        tracing::info!("keyed outcomes are kept in memory only on Windows");
        KeysHandle(Keys::Memory)
    }
    #[cfg(not(windows))]
    {
        let store = match KeyStore::open(&dir, now_ms()) {
            Ok(store) => Arc::new(store),
            Err(err) => {
                tracing::warn!(%err, "keyed outcome store unavailable: keyed calls are refused");
                return KeysHandle(Keys::Unavailable);
            }
        };
        store.ensure_pruning();
        KeysHandle(Keys::Durable(store))
    }
}

pub(crate) struct KeyStore {
    db: Mutex<Connection>,
    /// Random per file: arguments are kept as sha256(salt, arguments).
    salt: Vec<u8>,
    /// This host start; a running row with another one was left by a host that stopped.
    boot: String,
    domains: &'static [&'static dyn KeyDomain],
    /// Set once the hourly prune runs: started from the first call inside a Tokio runtime
    /// (an open outside one, e.g. a first synchronous use, starts it later; review P2).
    pruning: std::sync::atomic::AtomicBool,
    /// Tests: fail the n-th with_db call from now (0 = never).
    #[cfg(test)]
    pub(crate) fail_with_db: std::sync::atomic::AtomicUsize,
}

impl KeyStore {
    pub(crate) fn open(data_dir: &Path, now_ms: i64) -> rusqlite::Result<Self> {
        Self::open_with(data_dir, now_ms, DOMAINS)
    }

    fn open_with(
        data_dir: &Path,
        now_ms: i64,
        domains: &'static [&'static dyn KeyDomain],
    ) -> rusqlite::Result<Self> {
        // Its own folder, private to this user by mode and by ACL (macOS: no ACL entries;
        // Windows: an allow-list of exactly this user, inherited by the files made inside), as
        // the host's private staging folders are (review r3 P1).
        let dir = data_dir.join(DIR);
        private_dir(&dir).map_err(not_private)?;
        let path = dir.join(FILE);
        private_file(&path).map_err(not_private)?;
        let db = Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value BLOB NOT NULL);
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
        for suffix in ["-wal", "-shm"] {
            let mut side = path.clone().into_os_string();
            side.push(suffix);
            let side = Path::new(&side);
            if side.exists() {
                private_file(side).map_err(not_private)?;
            }
        }
        let store = Self {
            db: Mutex::new(db),
            salt,
            boot: uuid::Uuid::new_v4().simple().to_string(),
            domains,
            pruning: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_with_db: std::sync::atomic::AtomicUsize::new(0),
        };
        store.prune(now_ms)?;
        Ok(store)
    }

    /// Start the hourly prune if it does not run yet and a Tokio runtime is current; true once
    /// it runs. The task holds the store weakly, so it never keeps it alive.
    pub(crate) fn ensure_pruning(self: &Arc<Self>) -> bool {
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
    pub(crate) fn prune(&self, now_ms: i64) -> rusqlite::Result<usize> {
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
        Ok(pruned)
    }

    /// The one connection, under its lock, for a [KeyDomain]'s own queries (use
    /// `db.transaction()` for a compare-and-set). Blocking: call it in `spawn_blocking`.
    /// Inside it use only the *_in functions: the plain ones (reserve, complete, ...) take the
    /// same lock and would deadlock.
    #[allow(dead_code)] // the first domains (P5-K merge-back, P5-M approvals) land next
    pub(crate) fn with_db<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering;
            let n = self.fail_with_db.load(Ordering::SeqCst);
            if n > 0 {
                self.fail_with_db.store(n - 1, Ordering::SeqCst);
                if n == 1 {
                    return Err(rusqlite::Error::InvalidQuery);
                }
            }
        }
        f(&mut self.db.lock().expect("mcp keys"))
    }

    /// This host start's id: a row a domain marked as under way with another one was left by a
    /// host that stopped mid-way.
    #[allow(dead_code)] // the first domains land next
    pub(crate) fn boot(&self) -> &str {
        &self.boot
    }

    /// sha256(this file's salt, canonical JSON): how a domain keeps a payload it only compares.
    pub(crate) fn digest(&self, args: &Value) -> String {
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
    pub(crate) fn reserve(&self, key: &Key, args: &Value, now_ms: i64) -> rusqlite::Result<Found> {
        self.reserve_in(&self.db.lock().expect("mcp keys"), key, args, now_ms)
    }

    /// [KeyStore::reserve] on a connection (or transaction) the caller holds through
    /// [KeyStore::with_db]: how a domain admits its record and the key atomically.
    pub(crate) fn reserve_in(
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
    pub(crate) fn complete(
        &self,
        key: &Key,
        result: &SurfaceResult,
        now_ms: i64,
    ) -> rusqlite::Result<()> {
        self.complete_in(&self.db.lock().expect("mcp keys"), key, result, now_ms)
    }

    /// The key's row, read inside the caller's transaction: a domain checks the router's
    /// reservation is this start's running row before linking its record to it.
    pub(crate) fn state_in(
        &self,
        db: &Connection,
        key: &Key,
    ) -> rusqlite::Result<Option<KeyState>> {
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
    pub(crate) fn admit_in(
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
    pub(crate) fn complete_in(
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
    pub(crate) fn unknown(&self, key: &Key) -> rusqlite::Result<()> {
        self.unknown_in(&self.db.lock().expect("mcp keys"), key)
    }

    /// [KeyStore::unknown] inside the caller's transaction ([KeyStore::with_db]).
    pub(crate) fn unknown_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<()> {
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
    pub(crate) fn release(&self, key: &Key) -> rusqlite::Result<()> {
        self.release_in(&self.db.lock().expect("mcp keys"), key)
    }

    /// [KeyStore::release] inside the caller's transaction ([KeyStore::with_db]). Only this
    /// start's running row goes (nothing ran): an admitted, completed or unknown row stays.
    /// Releasing a key that is already gone is not an error (the router may release after a
    /// domain did).
    pub(crate) fn release_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<()> {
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
    pub(crate) fn orphan_unknown_in(&self, db: &Connection, key: &Key) -> rusqlite::Result<bool> {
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

#[cfg(all(test, not(windows)))]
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
}

#[cfg(all(test, not(windows)))]
mod handle_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::{KeyStore, Keys};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    /// The hourly prune starts at the first use inside a runtime, also when the store was
    /// opened outside one, and only once (review P2).
    #[test]
    fn pruning_starts_once_a_runtime_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        assert!(!store.ensure_pruning(), "no runtime: not started");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(store.ensure_pruning(), "started in the runtime");
            assert!(store.ensure_pruning(), "already running");
        });
    }

    /// A store that cannot be opened is refused, and opened on a later use once it can be;
    /// a working one is kept (review P2).
    #[tokio::test]
    async fn an_unavailable_store_is_opened_again_once_it_can_be() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        // A file where the store's folder goes: the open fails.
        let blocker = path.join("mcp-keys");
        std::fs::write(&blocker, b"not a folder").unwrap();
        assert!(matches!(host.keys().0, Keys::Unavailable));
        std::fs::remove_file(&blocker).unwrap();
        let opened = host.keys();
        let store = opened.durable().expect("opened once it can be").clone();
        let again = host.keys();
        assert!(
            Arc::ptr_eq(&store, again.durable().unwrap()),
            "kept, not reopened"
        );
    }
}
