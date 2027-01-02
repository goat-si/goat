//! Entry-host replica for remote thread cards, in a dedicated SQLite database.
//!
//! The caller owns transport ordering: only the current authenticated link may submit a
//! snapshot, a standalone removal, or a detach for its node. Deltas additionally check the
//! persisted generation and epoch. Use [RemoteCardCache::apply_delta] to commit mixed frames
//! and their resume cursor together. After eviction, a full snapshot can refill the cache.

mod page;
mod sql;
mod write;

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, TransactionBehavior, params};

use crate::contract::{ThreadCard, ThreadId};
use crate::sqlite_space;

pub use page::{KeysetCursor, RemoteCardFilter, RemoteCardPage, RemoteCardRow, RemoteCardStatus};
use sql::{
    ensure_additive_schema, load_cursor, meta_get, meta_set, parse_omitted_count, read_seq,
    schema_version,
};

pub const MAX_TOMBSTONES_PER_MACHINE: i64 = 4096;
const SCHEMA_VERSION: i64 = 1;
/// How long a peer write waits for another connection's write lock.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Legacy `auto_vacuum = NONE` databases above this size skip the one-time full VACUUM.
const AUTO_VACUUM_CONVERSION_MAX_BYTES: u64 = 256 * 1024 * 1024;
const META_AUTO_VACUUM_CONVERSION: &str = "auto_vacuum_conversion";

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("remote card cache SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("remote card cache SQLite open failed: {source} ({diagnostic})")]
    SqliteOpen {
        #[source]
        source: rusqlite::Error,
        diagnostic: Box<crate::sqlite_open_diag::SqliteOpenDiagnostic>,
    },
    #[error("remote card cache JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported remote card cache schema {0}")]
    SchemaVersion(i64),
    #[error("SQLite did not enable WAL mode")]
    WalUnavailable,
    #[error("remote card has an invalid updated_at timestamp")]
    InvalidTimestamp(#[from] time::error::Parse),
    #[error("remote card cache integer exceeds the SQLite range")]
    IntegerRange(#[from] std::num::TryFromIntError),
    #[error("remote card change is ahead of the supplied cursor")]
    ChangeAheadOfCursor,
    #[error("remote card frame is behind the saved cursor")]
    StaleFrame,
    #[error("remote card stream changed; an authoritative snapshot is required")]
    SnapshotRequired,
    #[error("remote card snapshot contains duplicate thread {0}")]
    DuplicateThread(ThreadId),
    #[error("remote card cache has no cursor for this machine")]
    UnknownMachine,
}

type Result<T> = std::result::Result<T, CacheError>;

impl CacheError {
    fn sqlite_open(path: &Path, source: rusqlite::Error) -> Self {
        if crate::sqlite_open_diag::is_open_storage_error(&source) {
            Self::SqliteOpen {
                diagnostic: Box::new(crate::sqlite_open_diag::probe_sqlite_open_failure(
                    path, &source,
                )),
                source,
            }
        } else {
            Self::Sqlite(source)
        }
    }

    pub fn sqlite_open_diagnostic(&self) -> Option<&crate::sqlite_open_diag::SqliteOpenDiagnostic> {
        match self {
            Self::SqliteOpen { diagnostic, .. } => Some(diagnostic),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRemoteCursor {
    /// Absent if the first snapshot was recorded before the transport announced a generation.
    pub generation: Option<String>,
    pub remote_epoch: String,
    pub remote_seq: u64,
    /// Per-machine revision of cached card and tombstone mutations.
    pub local_seq: u64,
    pub last_synced_at_ms: i64,
    pub detached: bool,
    pub detached_at_ms: Option<i64>,
    /// Cards evicted from SQLite by LRU/protected cap since the last full snapshot.
    pub omitted_count: u64,
}

/// A cached machine and the source cursor stored with its cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMachine {
    pub node_id: String,
    pub name: Option<String>,
    pub cursor: SavedRemoteCursor,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReplaceDiff {
    pub upserted: Vec<ThreadCard>,
    pub removed: Vec<ThreadId>,
}

/// One peer delta queued for [`RemoteCardCache::apply_peer_delta_batch`].
pub struct PeerDeltaBatchItem<'a> {
    pub node_id: &'a str,
    pub remote_epoch: &'a str,
    pub remote_seq: u64,
    pub cards: &'a [ThreadCard],
    pub removals: &'a [(ThreadId, u64)],
    pub name: &'a str,
    pub max_cards: usize,
}

pub struct RemoteCardCache {
    conn: Connection,
    writes: usize,
    needs_auto_vacuum_conversion: bool,
    conversion_tried_initial: bool,
}

impl RemoteCardCache {
    /// Opens a dedicated cache file. A failed migration or unknown version leaves data intact.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let map_open = |err: rusqlite::Error| CacheError::sqlite_open(path, err);
        let mut conn = Connection::open(path).map_err(map_open)?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(map_open)?;
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(map_open)?;
        // Check the schema before changing persistent journal mode, then repeat under the write lock.
        schema_version(&conn)?;
        // Brand-new files start incremental before WAL writes the first page. Existing NONE
        // databases convert lazily off the startup path on the writer thread.
        sqlite_space::prefer_incremental(&conn).map_err(map_open)?;
        conn.pragma_update(None, "journal_size_limit", 33_554_432_i64)
            .map_err(map_open)?;
        let mode: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(map_open)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(CacheError::WalUnavailable);
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if schema_version(&tx)? == 0 {
            tx.execute_batch(include_str!("remote_card_cache/schema.sql"))?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        ensure_additive_schema(&tx)?;
        let needs_auto_vacuum_conversion = !sqlite_space::read_free_space(&tx)?.incremental
            && meta_get(&tx, META_AUTO_VACUUM_CONVERSION)?.is_none();
        tx.commit()?;
        Ok(Self {
            conn,
            writes: 0,
            needs_auto_vacuum_conversion,
            conversion_tried_initial: false,
        })
    }

    // Run on the caller's writer thread before a write, so failures cannot follow a commit. Best effort: a busy or
    // failed pass never fails the peer change it runs before, it is retried on the next write.
    fn maintain_periodically(&mut self) -> Result<()> {
        if self.needs_auto_vacuum_conversion && !self.conversion_tried_initial {
            self.conversion_tried_initial = true;
            self.convert_legacy_auto_vacuum();
        }
        self.writes += 1;
        let interval = if cfg!(test) { 1 } else { 64 };
        if self.writes >= interval {
            self.writes = 0;
            if self.needs_auto_vacuum_conversion {
                self.convert_legacy_auto_vacuum();
            }
            // incremental_vacuum frees up to 256 pages per pass (guards pages > 0).
            let vacuumed = sqlite_space::incremental_vacuum(&self.conn, 256);
            // TRUNCATE without a busy handler: a reader holding WAL frames makes it report busy at once instead of
            // stalling this peer write for the 5 s busy timeout.
            self.conn.busy_timeout(Duration::ZERO)?;
            let checkpoint = self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    row.get::<_, i64>(0)
                });
            self.conn.busy_timeout(BUSY_TIMEOUT)?;
            // A busy, interrupted or failed pass runs again on the next write.
            if vacuumed.is_err() || !matches!(checkpoint, Ok(0)) {
                self.writes = interval - 1;
            }
        }
        Ok(())
    }

    /// One-time migration for legacy `auto_vacuum = NONE` databases on the writer thread.
    /// Uses a zero busy timeout so a pinned reader never stalls peer writes; busy attempts retry
    /// on the regular 64-write maintenance cadence, while oversized or permanent errors are
    /// recorded in `remote_cache_meta` so they never loop.
    fn convert_legacy_auto_vacuum(&mut self) {
        let Ok(space) = sqlite_space::read_free_space(&self.conn) else {
            return;
        };
        if space.incremental {
            self.needs_auto_vacuum_conversion = false;
            return;
        }
        if meta_get(&self.conn, META_AUTO_VACUUM_CONVERSION)
            .ok()
            .flatten()
            .is_some()
        {
            self.needs_auto_vacuum_conversion = false;
            return;
        }
        let db_bytes = space.page_count.saturating_mul(space.page_size);
        if db_bytes > AUTO_VACUUM_CONVERSION_MAX_BYTES {
            let _ = meta_set(&self.conn, META_AUTO_VACUUM_CONVERSION, "skipped_size");
            self.needs_auto_vacuum_conversion = false;
            return;
        }
        let _ = self.conn.busy_timeout(Duration::ZERO);
        let result =
            sqlite_space::convert_to_incremental(&self.conn, AUTO_VACUUM_CONVERSION_MAX_BYTES);
        let _ = self.conn.busy_timeout(BUSY_TIMEOUT);
        match result {
            Ok(true) => {
                let _ = sqlite_space::truncate_wal_if_idle(&self.conn);
                self.needs_auto_vacuum_conversion = false;
            }
            Ok(false) => {
                if sqlite_space::read_free_space(&self.conn).is_ok_and(|s| s.incremental) {
                    self.needs_auto_vacuum_conversion = false;
                } else {
                    let _ = meta_set(&self.conn, META_AUTO_VACUUM_CONVERSION, "skipped_size");
                    self.needs_auto_vacuum_conversion = false;
                }
            }
            Err(err)
                if matches!(
                    err.sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                ) =>
            {
                // Deferred while busy; retries on the regular 64-write maintenance cadence.
            }
            Err(_) => {
                let _ = meta_set(&self.conn, META_AUTO_VACUUM_CONVERSION, "failed");
                self.needs_auto_vacuum_conversion = false;
            }
        }
    }

    pub fn load_machine_cursor(&self, node_id: &str) -> Result<Option<SavedRemoteCursor>> {
        load_cursor(&self.conn, node_id)
    }

    /// Record the authenticated machine name, including for an empty snapshot.
    pub fn set_machine_name(&mut self, node_id: &str, name: &str) -> Result<()> {
        if self.conn.execute(
            "UPDATE remote_machines SET name = ?2 WHERE node_id = ?1",
            params![node_id, name],
        )? == 0
        {
            return Err(CacheError::UnknownMachine);
        }
        Ok(())
    }

    /// Inventory includes machines with an empty snapshot, ordered by node ID.
    pub fn list_machines(&self) -> Result<Vec<CachedMachine>> {
        let mut stmt = self.conn.prepare(
            "SELECT node_id, name, generation, remote_epoch, remote_seq, local_seq, \
             last_synced_at_ms, detached, detached_at_ms, counts_json FROM remote_machines ORDER BY node_id",
        )?;
        let rows = stmt.query_map([], |row| {
            let counts_json: Option<String> = row.get(9)?;
            Ok(CachedMachine {
                node_id: row.get(0)?,
                name: row.get(1)?,
                cursor: SavedRemoteCursor {
                    generation: row.get(2)?,
                    remote_epoch: row.get(3)?,
                    remote_seq: read_seq(row, 4)?,
                    local_seq: read_seq(row, 5)?,
                    last_synced_at_ms: row.get(6)?,
                    detached: row.get(7)?,
                    detached_at_ms: row.get(8)?,
                    omitted_count: parse_omitted_count(counts_json.as_deref()),
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Return the original source-numbered cards in sequence order for hydration.
    pub fn load_machine_cards(&self, node_id: &str) -> Result<Vec<ThreadCard>> {
        let mut stmt = self.conn.prepare(
            "SELECT card_json FROM remote_cards WHERE node_id = ?1 ORDER BY card_seq, thread_id",
        )?;
        let rows = stmt.query_map([node_id], |row| row.get::<_, String>(0))?;
        let mut cards = Vec::new();
        for row in rows {
            cards.push(serde_json::from_str(&row?)?);
        }
        Ok(cards)
    }
}

#[cfg(test)]
#[path = "remote_card_cache/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "remote_card_cache/hygiene_tests.rs"]
mod hygiene_tests;
