//! Delete-safe, rebuildable FTS5 trigram search index in `.index/fts.sqlite`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::MemoryIndexState;
use rusqlite::{Connection, OptionalExtension, params};

use crate::MemoryError;
use crate::io::ensure_dir_no_symlinks;
use crate::paths::INDEX_DIR;

mod refresh;

const INDEX_DB_FILE: &str = "fts.sqlite";
const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const INDEX_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
const INDEX_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

/// One document indexed into `.index/fts.sqlite`.
#[derive(Debug, Clone)]
pub struct IndexDoc {
    pub path: String,
    pub kind: String,
    pub revision: String,
    pub updated_at: String,
    pub bytes: u64,
    pub content: String,
}

/// Candidate returned by an FTS5 trigram BM25 query.
#[derive(Debug, Clone)]
pub struct FtsCandidate {
    pub path: String,
    pub kind: String,
    pub revision: String,
    pub updated_at: String,
    pub content: String,
    pub bm25: f64,
}

/// Wrapper around `.index/fts.sqlite`.
pub struct MemoryIndex {
    root: PathBuf,
    db_path: PathBuf,
    conn: Option<Connection>,
    state: MemoryIndexState,
    last_error: Option<String>,
    writes_since_maintenance: u64,
    /// Every upsert, removal and rebuild since open (compaction idle check).
    total_writes: u64,
}

impl MemoryIndex {
    /// Opens `.index/fts.sqlite`.
    /// If the index file does not exist yet:
    /// - When `has_existing_files` is `true`, marks state `Stale` (delete-safe: search falls back
    ///   to exact scan with `incomplete: true` until `rebuild()` runs).
    /// - When `has_existing_files` is `false` (brand-new store), initializes an empty `Ready` index.
    pub fn open(root: &Path, has_existing_files: bool) -> Result<Self, MemoryError> {
        let dir = ensure_dir_no_symlinks(root, Path::new(INDEX_DIR))?;
        let db_path = dir.join(INDEX_DB_FILE);

        if !db_path.exists() {
            if has_existing_files {
                return Ok(Self {
                    root: root.to_path_buf(),
                    db_path,
                    conn: None,
                    state: MemoryIndexState::Stale,
                    last_error: Some("index file missing; rebuild required".to_owned()),
                    writes_since_maintenance: 0,
                    total_writes: 0,
                });
            }
            let conn = open_and_init(root, &db_path)?;
            set_meta(&conn, "state", "ready")?;
            return Ok(Self {
                root: root.to_path_buf(),
                db_path,
                conn: Some(conn),
                state: MemoryIndexState::Ready,
                last_error: None,
                writes_since_maintenance: 0,
                total_writes: 0,
            });
        }

        match open_and_init(root, &db_path) {
            Ok(conn) => {
                let (state, last_error) = stored_state(&conn)?;
                Ok(Self {
                    root: root.to_path_buf(),
                    db_path,
                    conn: Some(conn),
                    state,
                    last_error,
                    writes_since_maintenance: 0,
                    total_writes: 0,
                })
            }
            Err(err) => Ok(Self {
                root: root.to_path_buf(),
                db_path,
                conn: None,
                state: MemoryIndexState::Error,
                last_error: Some(err.to_string()),
                writes_since_maintenance: 0,
                total_writes: 0,
            }),
        }
    }

    /// Checks whether `.index/fts.sqlite` still exists on disk and is healthy.
    pub fn refresh_health(&mut self) {
        if !self.db_path.exists() {
            self.conn = None;
            if self.state == MemoryIndexState::Ready {
                self.state = MemoryIndexState::Error;
                self.last_error = Some("index file was deleted; rebuild required".to_owned());
            }
            return;
        }
        if let Some(conn) = &self.conn
            && let Err(err) = conn.query_row("SELECT 1 FROM index_meta LIMIT 1", [], |r| {
                r.get::<_, i64>(0)
            })
            && refresh::shows_damage(&err)
        {
            self.conn = None;
            self.state = MemoryIndexState::Error;
            self.last_error = Some("index database unreadable; rebuild required".to_owned());
        }
    }

    pub fn state(&mut self) -> MemoryIndexState {
        self.refresh_health();
        self.state
    }

    /// Non-mutating health check for `&self` status snapshots.
    pub fn state_readonly(&self) -> (MemoryIndexState, Option<String>) {
        if !self.db_path.exists() && self.state == MemoryIndexState::Ready {
            return (
                MemoryIndexState::Error,
                Some("index file was deleted; rebuild required".to_owned()),
            );
        }
        (self.state, self.last_error.clone())
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Explicitly sets index state (e.g. `Building` during background rebuild or tests).
    pub fn set_state(&mut self, state: MemoryIndexState, error: Option<String>) {
        self.state = state;
        self.last_error = error.clone();
        if let Some(conn) = &self.conn {
            let s = match state {
                MemoryIndexState::Ready => "ready",
                MemoryIndexState::Building => "building",
                MemoryIndexState::Stale => "stale",
                MemoryIndexState::Error => "error",
            };
            let _ = set_meta(conn, "state", s);
            if let Some(err) = error {
                let _ = set_meta(conn, "error", &err);
            } else {
                let _ = conn.execute("DELETE FROM index_meta WHERE key = 'error'", []);
            }
        }
    }

    /// Upserts one document into the index if ready. Silently marks stale if DB is missing.
    pub fn upsert_doc(&mut self, doc: &IndexDoc) -> Result<(), MemoryError> {
        self.refresh_health();
        let Some(conn) = &mut self.conn else {
            return Ok(());
        };
        let tx = conn.transaction()?;
        tx.prepare_cached("DELETE FROM docs_fts WHERE path = ?1")?
            .execute(params![doc.path])?;
        put_doc(&tx, doc)?;
        put_terms(&tx, doc)?;
        tx.commit()?;
        self.record_write();
        Ok(())
    }

    /// Removes one document from the index immediately (used by delete & forget).
    pub fn remove_doc(&mut self, path: &str) -> Result<(), MemoryError> {
        self.refresh_health();
        let Some(conn) = &mut self.conn else {
            return Ok(());
        };
        let tx = conn.transaction()?;
        tx.prepare_cached("DELETE FROM docs WHERE path = ?1")?
            .execute(params![path])?;
        tx.prepare_cached("DELETE FROM docs_fts WHERE path = ?1")?
            .execute(params![path])?;
        tx.commit()?;
        self.record_write();
        Ok(())
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers on busy/locked states.
    pub fn maintain(&mut self, truncate: bool) {
        if let Some(conn) = &self.conn {
            maintain_sqlite(conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
            self.writes_since_maintenance = 0;
        }
    }

    /// Truncates the write-ahead log after a forget; see [truncate_wal_checked]. An index file
    /// that exists but could not be opened may still hold the forgotten text and no delete can
    /// reach it, so it is removed (the index is rebuildable; search falls back to the exact scan
    /// until the rebuild).
    pub fn purge_wal(&mut self) -> Result<(), MemoryError> {
        if let Some(conn) = &self.conn {
            return truncate_wal_checked(conn, INDEX_DB_FILE);
        }
        let dir = self.db_path.parent().map(Path::to_path_buf);
        let mut removed = false;
        if let Some(dir) = dir {
            for suffix in ["", "-wal", "-shm"] {
                let p = dir.join(format!("{INDEX_DB_FILE}{suffix}"));
                match fs::remove_file(&p) {
                    Ok(()) => removed = true,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(MemoryError::WalPurgeIncomplete {
                            db: INDEX_DB_FILE.to_owned(),
                            reason: format!("unopenable index could not be removed: {err}"),
                        });
                    }
                }
            }
        }
        if removed {
            self.state = MemoryIndexState::Stale;
            self.last_error = Some("index removed after a forget; rebuild required".to_owned());
            self.total_writes = self.total_writes.wrapping_add(1);
        }
        Ok(())
    }

    /// Number of writes since open.
    pub fn total_writes(&self) -> u64 {
        self.total_writes
    }

    fn record_write(&mut self) {
        self.total_writes = self.total_writes.wrapping_add(1);
        self.writes_since_maintenance = self.writes_since_maintenance.saturating_add(1);
        if self.writes_since_maintenance >= INDEX_MAINTENANCE_WRITE_INTERVAL {
            self.maintain(false);
        }
    }

    /// Rebuilds `.index/fts.sqlite` cleanly from scratch from the provided authoritative documents.
    /// Returns `(indexed_files, duration_ms)`.
    pub fn rebuild(&mut self, docs: &[IndexDoc]) -> Result<(u32, u64), MemoryError> {
        let start = Instant::now();
        self.conn = None;
        self.state = MemoryIndexState::Building;
        self.last_error = None;

        let dir = ensure_dir_no_symlinks(&self.root, Path::new(INDEX_DIR))?;
        self.db_path = dir.join(INDEX_DB_FILE);

        // Remove any old/corrupt sqlite files cleanly.
        for suffix in ["", "-wal", "-shm"] {
            let p = dir.join(format!("{INDEX_DB_FILE}{suffix}"));
            let _ = fs::remove_file(&p);
        }

        let mut conn = open_and_init(&self.root, &self.db_path)?;
        {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM docs", [])?;
            tx.execute("DELETE FROM docs_fts", [])?;
            for doc in docs {
                put_doc(&tx, doc)?;
                put_terms(&tx, doc)?;
            }
            tx.execute(
                "INSERT INTO index_meta (key, value) VALUES ('state', 'ready')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )?;
            tx.execute("DELETE FROM index_meta WHERE key = 'error'", [])?;
            tx.commit()?;
        }

        self.conn = Some(conn);
        self.state = MemoryIndexState::Ready;
        self.last_error = None;
        self.writes_since_maintenance = 0;
        self.total_writes = self.total_writes.wrapping_add(1);
        self.maintain(true);
        Ok((docs.len() as u32, start.elapsed().as_millis() as u64))
    }

    /// Queries the FTS5 trigram index using an FTS5 MATCH expression and returns ranked candidates.
    pub fn query_fts(
        &mut self,
        fts_expr: &str,
        limit: usize,
    ) -> Result<Vec<FtsCandidate>, MemoryError> {
        self.refresh_health();
        if self.state != MemoryIndexState::Ready {
            return Err(MemoryError::IndexUnavailable(
                self.last_error
                    .clone()
                    .unwrap_or_else(|| format!("index state is {:?}", self.state)),
            ));
        }
        let Some(conn) = &self.conn else {
            return Err(MemoryError::IndexUnavailable(
                "index connection unavailable".to_owned(),
            ));
        };

        let mut stmt = conn.prepare_cached(
            "SELECT d.path, d.kind, d.revision, d.updated_at, d.content, bm25(docs_fts) AS rank
             FROM docs_fts
             JOIN docs AS d ON d.path = docs_fts.path
             WHERE docs_fts MATCH ?1
             ORDER BY rank ASC, d.updated_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![fts_expr, limit as i64], |r| {
                Ok(FtsCandidate {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    revision: r.get(2)?,
                    updated_at: r.get(3)?,
                    content: r.get(4)?,
                    bm25: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

fn put_doc(conn: &Connection, doc: &IndexDoc) -> Result<(), rusqlite::Error> {
    conn.prepare_cached(
        "INSERT INTO docs (path, kind, revision, updated_at, bytes, content)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(path) DO UPDATE SET
           kind = excluded.kind,
           revision = excluded.revision,
           updated_at = excluded.updated_at,
           bytes = excluded.bytes,
           content = excluded.content",
    )?
    .execute(params![
        doc.path,
        doc.kind,
        doc.revision,
        doc.updated_at,
        doc.bytes as i64,
        doc.content,
    ])?;
    Ok(())
}

/// Adds the searchable text of a document that has none.
fn put_terms(conn: &Connection, doc: &IndexDoc) -> Result<(), rusqlite::Error> {
    conn.prepare_cached("INSERT INTO docs_fts (path, body) VALUES (?1, ?2)")?
        .execute(params![doc.path, doc.content])?;
    Ok(())
}

fn configure_auto_vacuum(conn: &Connection) -> Result<(), rusqlite::Error> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current != 2 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        if page_count > 0 {
            let _ = conn.execute_batch("VACUUM;");
        }
    }
    Ok(())
}

fn stored_state(conn: &Connection) -> Result<(MemoryIndexState, Option<String>), MemoryError> {
    let state = match get_meta(conn, "state")?.as_deref() {
        Some("building") => MemoryIndexState::Building,
        Some("stale") => MemoryIndexState::Stale,
        Some("error") => MemoryIndexState::Error,
        _ => MemoryIndexState::Ready,
    };
    Ok((state, get_meta(conn, "error")?))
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

fn open_and_init(root: &Path, db_path: &Path) -> Result<Connection, MemoryError> {
    let conn = Connection::open(db_path)?;
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
    configure_auto_vacuum(&conn)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
    conn.pragma_update(None, "journal_size_limit", INDEX_JOURNAL_SIZE_LIMIT_BYTES)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    // Sorts and temporary b-trees for ranked queries stay in memory instead of temp files. No
    // memory map: the file can be removed or replaced from outside, and refresh_health must be
    // able to report that instead of the host taking a SIGBUS.
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "mmap_size", 0)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS index_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS docs (
            path TEXT PRIMARY KEY,
            kind TEXT NOT NULL,
            revision TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            bytes INTEGER NOT NULL,
            content TEXT NOT NULL
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(
            path UNINDEXED,
            body,
            tokenize='trigram'
         );",
    )?;
    // Plain FTS5 deletes only append delete markers and keep the old trigram segments (enough
    // to rebuild the text) until a merge; secure-delete removes the entries in place so a
    // forgotten document leaves no terms behind. An index written before it still holds such
    // segments, so the first open with it rebuilds the index from its own content in the same
    // transaction (the secure_delete pragma zeroes the freed pages). The old pages stay in the
    // write-ahead log until a checked truncate, so the durable purge marker is written first and
    // the store clears it only once that truncate succeeds (also after a crash or a busy reader).
    let secure_delete: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM docs_fts_config WHERE k = 'secure-delete' AND v = 1)",
        [],
        |r| r.get(0),
    )?;
    if !secure_delete {
        crate::compaction::write_wal_purge_marker(root)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO docs_fts (docs_fts, rank) VALUES ('secure-delete', 1)",
            [],
        )?;
        tx.execute("INSERT INTO docs_fts (docs_fts) VALUES ('rebuild')", [])?;
        tx.commit()?;
    }
    Ok(conn)
}

/// Folds the write-ahead log into the main file and truncates it, or says why it could not: a
/// reader still using the log (busy) or an I/O error. Used where old page images must not stay
/// on disk (forget).
pub(crate) fn truncate_wal_checked(conn: &Connection, db: &str) -> Result<(), MemoryError> {
    let busy: i64 = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| r.get(0))
        .map_err(|err| MemoryError::WalPurgeIncomplete {
            db: db.to_owned(),
            reason: err.to_string(),
        })?;
    if busy != 0 {
        return Err(MemoryError::WalPurgeIncomplete {
            db: db.to_owned(),
            reason: "a reader still uses the log".to_owned(),
        });
    }
    Ok(())
}

fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, MemoryError> {
    let val = conn
        .prepare_cached("SELECT value FROM index_meta WHERE key = ?1")?
        .query_row(params![key], |r| r.get(0))
        .optional()?;
    Ok(val)
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), MemoryError> {
    conn.prepare_cached(
        "INSERT INTO index_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )?
    .execute(params![key, value])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_index_enables_incremental_auto_vacuum_and_checkpoints_wal() {
        let dir = tempfile::tempdir().unwrap();
        let mut idx = MemoryIndex::open(dir.path(), false).unwrap();

        let conn = idx.conn.as_ref().expect("index conn");
        let auto_vacuum: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        let autocheckpoint: i64 = conn
            .pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))
            .unwrap();
        assert_eq!(auto_vacuum, 2, "expected auto_vacuum = INCREMENTAL (2)");
        assert_eq!(autocheckpoint, SQLITE_WAL_AUTOCHECKPOINT_PAGES as i64);
        // temp_store 2 = MEMORY; no memory map, so an outside removal stays a reported error.
        let temp_store: i64 = conn
            .pragma_query_value(None, "temp_store", |r| r.get(0))
            .unwrap();
        assert_eq!(temp_store, 2);
        let mmap: i64 = conn
            .pragma_query_value(None, "mmap_size", |r| r.get(0))
            .unwrap();
        assert_eq!(mmap, 0);

        for i in 0..48 {
            let body = format!("memory document payload {i} {}", "x".repeat(8192));
            idx.upsert_doc(&IndexDoc {
                path: format!("notes/doc-{i}.md"),
                kind: "concept".to_owned(),
                revision: format!("rev-{i}"),
                updated_at: "2026-12-01T00:00:00Z".to_owned(),
                bytes: body.len() as u64,
                content: body,
            })
            .unwrap();
        }
        for i in 0..40 {
            idx.remove_doc(&format!("notes/doc-{i}.md")).unwrap();
        }

        let freelist_before: i64 = idx
            .conn
            .as_ref()
            .unwrap()
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(
            freelist_before > 20,
            "expected > 20 freelist pages before vacuum, got {freelist_before}"
        );

        idx.maintain(true);

        let freelist_after: i64 = idx
            .conn
            .as_ref()
            .unwrap()
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(
            freelist_before - freelist_after >= 20,
            "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
        );

        let wal_path = dir.path().join(".index/fts.sqlite-wal");
        if wal_path.exists() {
            assert_eq!(
                fs::metadata(&wal_path).unwrap().len(),
                0,
                "expected WAL to be truncated to 0 bytes after maintenance"
            );
        }
    }

    #[test]
    fn memory_index_migrates_legacy_auto_vacuum_none_to_incremental() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join(INDEX_DIR);
        fs::create_dir_all(&index_dir).unwrap();
        let db_path = index_dir.join(INDEX_DB_FILE);

        {
            let legacy = Connection::open(&db_path).unwrap();
            legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
            legacy
                .execute_batch(
                    "CREATE TABLE index_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                     INSERT INTO index_meta (key, value) VALUES ('state', 'ready');",
                )
                .unwrap();
            let mode: i64 = legacy
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .unwrap();
            assert_eq!(mode, 0);
        }

        let idx = MemoryIndex::open(dir.path(), true).unwrap();
        let conn = idx.conn.as_ref().expect("migrated conn");
        let mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 2, "legacy DB should migrate to INCREMENTAL (2)");
    }
}
