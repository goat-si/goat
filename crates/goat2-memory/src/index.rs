//! Delete-safe, rebuildable FTS5 trigram search index in `.index/fts.sqlite`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use goat2_contracts::MemoryIndexState;
use rusqlite::{Connection, OptionalExtension, params};

use crate::MemoryError;
use crate::io::ensure_dir_no_symlinks;
use crate::paths::INDEX_DIR;

const INDEX_DB_FILE: &str = "fts.sqlite";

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
                });
            }
            let conn = open_and_init(&db_path)?;
            set_meta(&conn, "state", "ready")?;
            return Ok(Self {
                root: root.to_path_buf(),
                db_path,
                conn: Some(conn),
                state: MemoryIndexState::Ready,
                last_error: None,
            });
        }

        match open_and_init(&db_path) {
            Ok(conn) => {
                let state = match get_meta(&conn, "state")?.as_deref() {
                    Some("building") => MemoryIndexState::Building,
                    Some("stale") => MemoryIndexState::Stale,
                    Some("error") => MemoryIndexState::Error,
                    _ => MemoryIndexState::Ready,
                };
                let last_error = get_meta(&conn, "error")?;
                Ok(Self {
                    root: root.to_path_buf(),
                    db_path,
                    conn: Some(conn),
                    state,
                    last_error,
                })
            }
            Err(err) => Ok(Self {
                root: root.to_path_buf(),
                db_path,
                conn: None,
                state: MemoryIndexState::Error,
                last_error: Some(err.to_string()),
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
            && conn
                .query_row("SELECT 1 FROM index_meta LIMIT 1", [], |r| {
                    r.get::<_, i64>(0)
                })
                .is_err()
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
        tx.execute("DELETE FROM docs_fts WHERE path = ?1", params![doc.path])?;
        tx.execute(
            "INSERT INTO docs (path, kind, revision, updated_at, bytes, content)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET
               kind = excluded.kind,
               revision = excluded.revision,
               updated_at = excluded.updated_at,
               bytes = excluded.bytes,
               content = excluded.content",
            params![
                doc.path,
                doc.kind,
                doc.revision,
                doc.updated_at,
                doc.bytes as i64,
                doc.content,
            ],
        )?;
        tx.execute(
            "INSERT INTO docs_fts (path, body) VALUES (?1, ?2)",
            params![doc.path, doc.content],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes one document from the index immediately (used by delete & forget).
    pub fn remove_doc(&mut self, path: &str) -> Result<(), MemoryError> {
        self.refresh_health();
        let Some(conn) = &mut self.conn else {
            return Ok(());
        };
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM docs WHERE path = ?1", params![path])?;
        tx.execute("DELETE FROM docs_fts WHERE path = ?1", params![path])?;
        tx.commit()?;
        Ok(())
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

        let mut conn = open_and_init(&self.db_path)?;
        {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM docs", [])?;
            tx.execute("DELETE FROM docs_fts", [])?;
            for doc in docs {
                tx.execute(
                    "INSERT INTO docs (path, kind, revision, updated_at, bytes, content)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        doc.path,
                        doc.kind,
                        doc.revision,
                        doc.updated_at,
                        doc.bytes as i64,
                        doc.content,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO docs_fts (path, body) VALUES (?1, ?2)",
                    params![doc.path, doc.content],
                )?;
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

        let mut stmt = conn.prepare(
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

fn open_and_init(db_path: &Path) -> Result<Connection, MemoryError> {
    let conn = Connection::open(db_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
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
    Ok(conn)
}

fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, MemoryError> {
    let val = conn
        .query_row(
            "SELECT value FROM index_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(val)
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), MemoryError> {
    conn.execute(
        "INSERT INTO index_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}
