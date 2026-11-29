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

use std::path::Path;
use std::sync::Mutex;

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

pub(crate) struct KeyStore {
    db: Mutex<Connection>,
    /// Random per file: arguments are kept as sha256(salt, arguments).
    salt: Vec<u8>,
    /// This host start; a running row with another one was left by a host that stopped.
    boot: String,
}

impl KeyStore {
    pub(crate) fn open(data_dir: &Path, now_ms: i64) -> rusqlite::Result<Self> {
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
        };
        store.prune(now_ms)?;
        Ok(store)
    }

    /// Drop expired completed rows (at open, on each reservation and on the host's timer), so
    /// the file holds about a day of answered keyed calls. A row still running (a call under
    /// way, or one a stopped host never settled) is kept: its outcome stays unknown and its key
    /// never runs again (v1 deletes only completed rows; review P1).
    pub(crate) fn prune(&self, now_ms: i64) -> rusqlite::Result<usize> {
        self.db.lock().expect("mcp keys").execute(
            "DELETE FROM mcp_keys WHERE state = 'completed' AND expires_at <= ?1",
            params![now_ms],
        )
    }

    fn digest(&self, args: &Value) -> String {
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
        let db = self.db.lock().expect("mcp keys");
        db.execute(
            "DELETE FROM mcp_keys WHERE state = 'completed' AND expires_at <= ?1",
            params![now_ms],
        )?;
        let digest = self.digest(args);
        let row: Option<(String, String, Option<String>)> = db
            .query_row(
                "SELECT args_digest, state, result FROM mcp_keys
                 WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3",
                params![key.0, key.1, key.2],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((stored, state, result)) = row else {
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
        Ok(match (state.as_str(), result) {
            ("completed", Some(result)) => match serde_json::from_str(&result) {
                Ok(result) => Found::Replay(Box::new(result)),
                Err(_) => Found::Unknown,
            },
            _ => Found::Unknown,
        })
    }

    /// The call answered with an outcome to keep (anything but a release).
    pub(crate) fn complete(&self, key: &Key, result: &SurfaceResult) -> rusqlite::Result<()> {
        let result = serde_json::to_string(result)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        // Too large to keep: the key stays taken, and a replay says the outcome is unknown.
        let result = (result.len() <= MAX_RESULT_BYTES).then_some(result);
        let changed = self.db.lock().expect("mcp keys").execute(
            "UPDATE mcp_keys SET state = 'completed', result = ?4
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?5",
            params![key.0, key.1, key.2, result, self.boot],
        )?;
        // This start's running row must still be there; otherwise the outcome was not kept.
        if changed == 1 {
            Ok(())
        } else {
            Err(rusqlite::Error::QueryReturnedNoRows)
        }
    }

    /// Effects are uncertain (v1 `unknown`): the key stays taken, never expires (only completed
    /// rows do) and replays as an unknown outcome.
    pub(crate) fn unknown(&self, key: &Key) -> rusqlite::Result<()> {
        let changed = self.db.lock().expect("mcp keys").execute(
            "UPDATE mcp_keys SET state = 'unknown', result = NULL
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?4",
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
        self.db.lock().expect("mcp keys").execute(
            "DELETE FROM mcp_keys
             WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3 AND boot = ?4",
            params![key.0, key.1, key.2, self.boot],
        )?;
        Ok(())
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
            store.complete(&key("a"), &refusal).unwrap();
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
            store.complete(&key("d"), &large).unwrap();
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
            store.complete(&key("done"), &ok).unwrap();
            // A completion whose running row is gone is not kept.
            assert!(store.complete(&key("never-reserved"), &ok).is_err());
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
        store.complete(&key("o"), &ok).unwrap();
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
