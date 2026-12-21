//! Sibling shell-store layout, `0xdead10cc`-safe WAL configuration, and schema-hook seam (`M1-0`).
//!
//! Per RFC Section 1.4, `conversations.sqlite` stays at `user_version = 1` (`store::SCHEMA_VERSION`)
//! until post-soak so a pre-mutation cold rollback to a v1 RN build never hits
//! `CacheError::UnsupportedSchema(2)`. Native shell/KV/FTS/outbox tables owned by `M1-C` live in a
//! sibling `shell-store.sqlite` beside `conversations.sqlite`, sharing the same directory protection
//! class, backup exclusions, and `0xdead10cc`-prevention pragmas (`NO_CKPT_ON_CLOSE=1`, `mmap_size=0`,
//! `SQLITE_FCNTL_PERSIST_WAL=1`, `journal_mode=WAL`, `locking_mode=NORMAL`).

use std::ffi::{c_int, c_void};
use std::path::{Component, Path, PathBuf};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, Transaction, TransactionBehavior, ffi};

use crate::CacheConfig;
use crate::error::CacheError;

/// Sibling SQLite database filename for `M1-C` shell/KV/FTS/outbox tables.
pub const SHELL_STORE_FILENAME: &str = "shell-store.sqlite";

/// Schema version of `conversations.sqlite` (v4: v3 conditional CJK FTS5 bigram index + v4 root/priority/launcher indexes & materialized counts).
pub const CONVERSATION_SCHEMA_VERSION: i64 = 4;

/// Maximum `PRAGMA user_version` accepted by SQLite's signed 32-bit header slot (`i32::MAX`).
pub const MAX_SIBLING_SCHEMA_VERSION: i64 = i32::MAX as i64;

const _: () = assert!(
    CONVERSATION_SCHEMA_VERSION == crate::store::SCHEMA_VERSION,
    "CONVERSATION_SCHEMA_VERSION must match store::SCHEMA_VERSION"
);

/// Canonical paths for the conversation cache (`conversations.sqlite`) and its sibling shell store
/// (`shell-store.sqlite`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiblingStoreLayout {
    conversations_path: PathBuf,
    shell_store_path: PathBuf,
}

impl SiblingStoreLayout {
    /// Derives the sibling `shell-store.sqlite` path next to `conversations_path`.
    ///
    /// Rejects empty paths, directory paths (including trailing slashes and `.`/`..` endings), and
    /// paths whose filename case-insensitively aliases `shell-store.sqlite` (protecting
    /// case-insensitive filesystems such as APFS and NTFS).
    pub fn from_conversations_path(path: impl Into<PathBuf>) -> Result<Self, CacheError> {
        let conversations_path = path.into();
        let raw = conversations_path.to_string_lossy();
        if raw.is_empty()
            || raw == "."
            || raw.ends_with('/')
            || raw.ends_with('\\')
            || raw.ends_with("/.")
            || raw.ends_with("\\.")
        {
            return Err(CacheError::InvalidInput(
                "conversations database path must name a file, not a directory".into(),
            ));
        }
        let Some(Component::Normal(file_os)) = conversations_path.components().next_back() else {
            return Err(CacheError::InvalidInput(
                "conversations database path must end in a normal filename".into(),
            ));
        };
        let Some(file_name) = file_os.to_str() else {
            return Err(CacheError::InvalidInput(
                "conversations database filename must be valid UTF-8".into(),
            ));
        };
        if file_name.is_empty() {
            return Err(CacheError::InvalidInput(
                "conversations database filename cannot be empty".into(),
            ));
        }
        if file_name.eq_ignore_ascii_case(SHELL_STORE_FILENAME) {
            return Err(CacheError::InvalidInput(format!(
                "conversations database path must not alias {SHELL_STORE_FILENAME}"
            )));
        }
        let shell_store_path = match conversations_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(SHELL_STORE_FILENAME),
            _ => PathBuf::from(SHELL_STORE_FILENAME),
        };
        Ok(Self {
            conversations_path,
            shell_store_path,
        })
    }

    pub fn conversations_path(&self) -> &Path {
        &self.conversations_path
    }

    pub fn shell_store_path(&self) -> &Path {
        &self.shell_store_path
    }
}

/// Configures a sibling `shell-store.sqlite` connection with the exact `0xdead10cc`-safe SQLite
/// settings enforced on `conversations.sqlite`:
/// - `busy_timeout = config.busy_timeout`
/// - `SQLITE_FCNTL_PERSIST_WAL = 1`
/// - `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE = true`
/// - `locking_mode = NORMAL`
/// - `mmap_size = 0`
/// - `journal_mode = WAL`
/// - writer: `synchronous = NORMAL`, `journal_size_limit`, `wal_autocheckpoint = 0`
/// - reader: `query_only = true`
pub fn configure_sibling_wal_connection(
    conn: &Connection,
    read_only: bool,
    config: &CacheConfig,
) -> Result<(), CacheError> {
    conn.busy_timeout(config.busy_timeout)?;
    set_persist_wal(conn)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    let locking: String = conn.query_row("PRAGMA locking_mode", [], |row| row.get(0))?;
    if !locking.eq_ignore_ascii_case("normal") {
        return Err(CacheError::NotNormalLocking(locking));
    }
    conn.pragma_update(None, "mmap_size", 0)?;
    // Bounded page cache (2 MiB) and WAL size limit on EVERY sibling connection (writer & readers),
    // matching `conversations.sqlite` (`connection.rs`) so mobile page cache never grows unboundedly.
    conn.pragma_update(None, "cache_size", -crate::connection::PAGE_CACHE_KIB)?;
    conn.pragma_update(None, "journal_size_limit", config.journal_size_limit_bytes)?;
    if !read_only {
        let pages: i64 = conn.query_row("PRAGMA page_count", [], |row| row.get(0))?;
        if pages == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
    }
    let mode: String = if read_only {
        conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?
    } else {
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?
    };
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(CacheError::NotWal(mode));
    }
    if read_only {
        conn.pragma_update(None, "query_only", true)?;
    } else {
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", 0)?;
    }
    Ok(())
}

fn set_persist_wal(conn: &Connection) -> Result<(), CacheError> {
    let mut on: c_int = 1;
    // SAFETY: `conn` is live and used exclusively on the calling thread; SQLITE_FCNTL_PERSIST_WAL
    // reads and writes the single `c_int` pointed to by `&raw mut on` during the call.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_PERSIST_WAL,
            (&raw mut on).cast::<c_void>(),
        )
    };
    if rc != ffi::SQLITE_OK {
        return Err(CacheError::Sqlite(rusqlite::Error::SqliteFailure(
            ffi::Error::new(rc),
            Some("SQLITE_FCNTL_PERSIST_WAL".into()),
        )));
    }
    Ok(())
}

/// Schema initializer seam implemented by `M1-C` for the sibling shell store.
pub trait SchemaHook: Send + Sync {
    /// Target positive `PRAGMA user_version` for the sibling database.
    fn schema_version(&self) -> i64;

    /// Applies DDL inside an already-open `BEGIN IMMEDIATE` transaction when `user_version == 0`.
    fn apply_schema(&self, conn: &Connection) -> Result<(), CacheError>;

    /// Migrates an existing sibling database from `from_version` (`1 <= from_version < schema_version()`)
    /// to `schema_version()` inside an already-open `BEGIN IMMEDIATE` transaction.
    ///
    /// Default implementation fails closed with `CacheError::UnsupportedSchema(from_version)`.
    fn migrate_schema(&self, _conn: &Connection, from_version: i64) -> Result<(), CacheError> {
        Err(CacheError::UnsupportedSchema(from_version))
    }
}

/// Ensures a sibling SQLite connection is initialized to `hook.schema_version()`.
///
/// Matches `store::ensure_schema` locking semantics: an already-initialized database only runs a
/// read `PRAGMA user_version` check and takes no write lock; a fresh database (`user_version == 0`)
/// or an older supported schema (`1 <= user_version < target`) initializes/migrates inside a single
/// `BEGIN IMMEDIATE` transaction with double-checked version validation and read-back verification
/// against SQLite's signed 32-bit `user_version` slot (`1..=i32::MAX`).
pub fn ensure_sibling_schema(conn: &Connection, hook: &dyn SchemaHook) -> Result<i64, CacheError> {
    let target = hook.schema_version();
    if !(1..=MAX_SIBLING_SCHEMA_VERSION).contains(&target) {
        return Err(CacheError::InvalidInput(format!(
            "sibling schema version must be in 1..={MAX_SIBLING_SCHEMA_VERSION} (got {target})"
        )));
    }
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        v if v == target => Ok(v),
        v if v == 0 || (1..target).contains(&v) => {
            let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
            let current: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            match current {
                0 => {
                    hook.apply_schema(&tx)?;
                    tx.pragma_update(None, "user_version", target)?;
                    let persisted: i64 =
                        tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
                    if persisted != target {
                        return Err(CacheError::UnsupportedSchema(persisted));
                    }
                    tx.commit()?;
                    Ok(persisted)
                }
                v if (1..target).contains(&v) => {
                    hook.migrate_schema(&tx, v)?;
                    tx.pragma_update(None, "user_version", target)?;
                    let persisted: i64 =
                        tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
                    if persisted != target {
                        return Err(CacheError::UnsupportedSchema(persisted));
                    }
                    tx.commit()?;
                    Ok(persisted)
                }
                v if v == target => {
                    tx.commit()?;
                    Ok(v)
                }
                other => Err(CacheError::UnsupportedSchema(other)),
            }
        }
        other => Err(CacheError::UnsupportedSchema(other)),
    }
}
