//! The durable record of used secret requests. A value is decrypted only after its row is on disk.
//!
//! Rows are never deleted: an old row is what refuses a replay after a clock change.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

use super::IntakeError;

/// How long the host keeps a stored answer (goat2-host-secrets SECRET_REF_TTL_MS).
const VALUE_LIFE_MS: i64 = 24 * 60 * 60 * 1000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS burned(
  request_id TEXT NOT NULL,
  thread_id TEXT NOT NULL,
  target_node_id TEXT NOT NULL,
  canonical_origin TEXT,
  burned_at INTEGER NOT NULL,
  scope TEXT NOT NULL,
  source_device TEXT NOT NULL,
  source_key TEXT NOT NULL,
  source_node TEXT,
  revoked_at INTEGER,
  discarded_at INTEGER,
  PRIMARY KEY(request_id, thread_id, target_node_id));
CREATE INDEX IF NOT EXISTS burned_scope ON burned(scope) WHERE discarded_at IS NULL;
CREATE TABLE IF NOT EXISTS lost(at INTEGER NOT NULL);
";

/// The request a sealed answer uses up. The origin is stored but is not part of the key, so
/// changing it cannot make a second row.
#[derive(Debug, Clone, Copy)]
pub struct BurnId<'a> {
    pub request_id: &'a str,
    pub thread_id: &'a str,
    pub target_node_id: &'a str,
    pub canonical_origin: Option<&'a str>,
}

/// Who sent the accepted envelope, so that a later revoke finds the value.
#[derive(Debug, Clone, Copy)]
pub struct BurnSource<'a> {
    /// The pairing id, which is new for every pairing.
    pub device: &'a str,
    /// Fingerprint of the signing key of that pairing.
    pub key: &'a str,
    /// The peer machine that passed the envelope on.
    pub node: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
pub enum RevokedSource<'a> {
    /// A phone of this machine. Phones of a linked machine go with that machine.
    Device(&'a str),
    Node(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurnedRequest {
    pub request_id: String,
    pub thread_id: String,
    pub scope: String,
}

pub struct BurnLedger {
    conn: Mutex<Connection>,
    path: PathBuf,
    /// The file that was opened. Another one under the same path has another history.
    file: FileId,
}

impl BurnLedger {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("mesh").join("secret-burn.sqlite")
    }

    /// Whether this machine ever had a ledger, also when it is gone now.
    pub fn existed(data_dir: &Path) -> bool {
        let path = Self::path(data_dir);
        marker(&path).exists() || path.exists()
    }

    /// Opens or creates the ledger. Any setting that would weaken durability refuses.
    pub fn open(data_dir: &Path) -> Result<Self, IntakeError> {
        let path = Self::path(data_dir);
        let (conn, file) = open_connection(&path).map_err(|error| {
            tracing::warn!(%error, "the record of used secret requests did not open");
            IntakeError::LedgerUnavailable
        })?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
            file,
        })
    }

    /// Ok(()) for the one caller that inserted the row. Any other result, errors included, refuses.
    pub fn check_and_burn(
        &self,
        id: &BurnId<'_>,
        scope: &str,
        source: &BurnSource<'_>,
        now_ms: i64,
    ) -> Result<(), IntakeError> {
        let inserted = self.write(|tx| {
            tx.execute(
                "INSERT INTO burned(request_id, thread_id, target_node_id, canonical_origin,
                   burned_at, scope, source_device, source_key, source_node)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT DO NOTHING",
                params![
                    id.request_id,
                    id.thread_id,
                    id.target_node_id,
                    id.canonical_origin,
                    now_ms,
                    scope,
                    source.device,
                    source.key,
                    source.node,
                ],
            )
        })?;
        if inserted == 1 {
            Ok(())
        } else {
            Err(IntakeError::AlreadyUsed)
        }
    }

    pub fn is_burned(
        &self,
        request_id: &str,
        thread_id: &str,
        target_node_id: &str,
    ) -> Result<bool, IntakeError> {
        self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM burned
                 WHERE request_id = ?1 AND thread_id = ?2 AND target_node_id = ?3)",
                params![request_id, thread_id, target_node_id],
                |row| row.get(0),
            )
        })
    }

    /// Phones of this machine whose values are not revoked.
    pub fn phone_sources(&self) -> Result<BTreeSet<String>, IntakeError> {
        self.read(|conn| {
            conn.prepare(
                "SELECT DISTINCT source_device FROM burned
                 WHERE source_node IS NULL AND revoked_at IS NULL AND discarded_at IS NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect()
        })
    }

    /// Blocks every value from this source. The caller removes the values afterwards.
    pub fn revoke(&self, source: RevokedSource<'_>, now_ms: i64) -> Result<usize, IntakeError> {
        let (matches, id) = match source {
            RevokedSource::Device(id) => ("source_node IS NULL AND source_device", id),
            RevokedSource::Node(id) => ("source_node", id),
        };
        self.write(|tx| {
            tx.execute(
                &format!(
                    "UPDATE burned SET revoked_at = ?1
                     WHERE {matches} = ?2 AND revoked_at IS NULL AND discarded_at IS NULL"
                ),
                params![now_ms, id],
            )
        })
    }

    /// Revoked values whose copies are not all gone yet.
    pub fn awaiting_removal(&self) -> Result<Vec<BurnedRequest>, IntakeError> {
        self.read(|conn| {
            conn.prepare(
                "SELECT request_id, thread_id, scope FROM burned
                 WHERE revoked_at IS NOT NULL AND discarded_at IS NULL
                 ORDER BY burned_at, request_id",
            )?
            .query_map([], |row| {
                Ok(BurnedRequest {
                    request_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    scope: row.get(2)?,
                })
            })?
            .collect()
        })
    }

    /// Records that every copy of a revoked value is gone.
    pub fn mark_discarded(
        &self,
        request_id: &str,
        thread_id: &str,
        now_ms: i64,
    ) -> Result<(), IntakeError> {
        self.write(|tx| {
            tx.execute(
                "UPDATE burned SET discarded_at = ?1
                 WHERE request_id = ?2 AND thread_id = ?3
                   AND revoked_at IS NOT NULL AND discarded_at IS NULL",
                params![now_ms, request_id, thread_id],
            )
        })
        .map(|_| ())
    }

    /// Whether the scope may hold a value from a revoked source: one that is marked and not removed, or, while the list
    /// of its kind of source was not compared, any that has not expired. After an earlier ledger was lost, every scope
    /// is blocked until the values of that time have expired.
    pub fn is_blocked(
        &self,
        scope: &str,
        phones_compared: bool,
        nodes_compared: bool,
        now_ms: i64,
    ) -> Result<bool, IntakeError> {
        // A time in the future also counts as recent: the clock was set back.
        let recent = now_ms.saturating_sub(VALUE_LIFE_MS);
        self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM lost WHERE at > ?4) OR EXISTS(SELECT 1 FROM burned
                 WHERE scope = ?1 AND discarded_at IS NULL AND (revoked_at IS NOT NULL
                   OR (burned_at > ?4 AND CASE WHEN source_node IS NULL THEN NOT ?2 ELSE NOT ?3 END)))",
                params![scope, phones_compared, nodes_compared, recent],
                |row| row.get(0),
            )
        })
    }

    fn write<T>(
        &self,
        work: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, IntakeError> {
        self.require_same_file()?;
        let mut conn = self.lock();
        let done = (|| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = work(&tx)?;
            tx.commit()?;
            Ok(value)
        })();
        done.map_err(unavailable)
    }

    fn read<T>(
        &self,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, IntakeError> {
        self.require_same_file()?;
        work(&self.lock()).map_err(unavailable)
    }

    /// SQLite goes on with a file that was deleted or replaced, and nobody would see its rows after a restart.
    fn require_same_file(&self) -> Result<(), IntakeError> {
        if file_id(&self.path).is_ok_and(|now| now == self.file) {
            return Ok(());
        }
        tracing::warn!("the record of used secret requests was replaced or deleted");
        Err(IntakeError::LedgerUnavailable)
    }

    /// A panic inside a transaction rolls it back, so the connection stays usable.
    pub(super) fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn unavailable(error: rusqlite::Error) -> IntakeError {
    tracing::warn!(%error, "the record of used secret requests failed");
    IntakeError::LedgerUnavailable
}

#[derive(Debug, thiserror::Error)]
enum OpenError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Sql(#[from] rusqlite::Error),
    #[error("setting {0} was not accepted")]
    Setting(&'static str),
}

#[cfg(unix)]
type FileId = (u64, u64);
/// Without a stable file number only a missing file is noticed.
#[cfg(not(unix))]
type FileId = ();

fn file_id(path: &Path) -> std::io::Result<FileId> {
    let meta = std::fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        Ok(())
    }
}

/// Stays when the ledger is lost, so that a new one knows it is not the first.
fn marker(ledger: &Path) -> PathBuf {
    ledger.with_extension("created")
}

fn open_connection(path: &Path) -> Result<(Connection, FileId), OpenError> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(OpenError::Setting("path"));
    };
    std::fs::create_dir_all(dir)?;
    // The data folder may be reached through a link, which NOFOLLOW would refuse. The file itself may not be one.
    let dir = &dir.canonicalize()?;
    let path = &dir.join(name);
    let lost = !path.exists() && marker(path).exists();
    create_owner_only(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    sqlite_space::prefer_incremental(&conn)?;
    let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(OpenError::Setting("journal_mode"));
    }
    conn.pragma_update(
        None,
        "journal_size_limit",
        sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
    )?;
    set_and_check(&conn, "synchronous", 2)?;
    #[cfg(target_os = "macos")]
    {
        set_and_check(&conn, "fullfsync", 1)?;
        set_and_check(&conn, "checkpoint_fullfsync", 1)?;
    }
    conn.execute_batch(SCHEMA)?;
    if lost {
        tracing::warn!(
            "the record of used secret requests was lost; secrets are blocked until the old ones expire"
        );
        let now_ms = i64::try_from(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis()))
            .unwrap_or(i64::MAX);
        conn.execute("INSERT INTO lost(at) VALUES(?1)", params![now_ms])?;
    }
    create_owner_only(&marker(path))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok((conn, file_id(path)?))
}

fn set_and_check(conn: &Connection, name: &'static str, value: i64) -> Result<(), OpenError> {
    conn.pragma_update(None, name, value)?;
    let read: i64 = conn.pragma_query_value(None, name, |row| row.get(0))?;
    if read == value {
        Ok(())
    } else {
        Err(OpenError::Setting(name))
    }
}

/// Creates the file for this user only, and refuses a link in its place. SQLite gives its
/// side files the same mode.
fn create_owner_only(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.sync_all()
}
