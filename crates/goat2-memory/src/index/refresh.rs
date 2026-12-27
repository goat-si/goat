//! Brings the index in line with the memory files by writing only the rows that differ.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use goat2_contracts::MemoryIndexState;
use rusqlite::{Connection, ErrorCode, params};

use super::{IndexDoc, MemoryIndex};
use crate::MemoryError;

/// Changed or removed documents a refresh writes row by row, at least; [REBUILD_SHARE] raises it.
const ROW_WRITES_MIN: usize = 8;
/// A refresh that must remove more than one in this many texts rebuilds: taking a text out of the terms
/// in place costs about 20 times as much as adding one (`examples/fts_refresh_bench.rs`).
const REBUILD_SHARE: usize = 20;

impl MemoryIndex {
    /// Makes the index hold exactly `docs` and returns `(indexed_files, duration_ms)`, like
    /// [Self::rebuild], but writes only the rows that differ. It compares the stored text itself, so it
    /// also repairs rows that were changed while the host was off or behind its back.
    ///
    /// Rebuilds from scratch when the index is missing, unreadable or not ready, when SQLite or the
    /// full-text integrity check reports damage, and when so many texts changed that a rebuild costs less.
    /// Any other error (another writer, a full disk) is returned and leaves the index as it was.
    pub fn refresh(&mut self, docs: &[IndexDoc]) -> Result<(u32, u64), MemoryError> {
        let start = Instant::now();
        self.reopen()?;
        if self.state() == MemoryIndexState::Ready
            && let Some(conn) = self.conn.as_mut()
        {
            match write_differences(conn, docs) {
                Ok(Some(changed)) => {
                    for _ in 0..changed {
                        self.record_write();
                    }
                    return Ok((docs.len() as u32, start.elapsed().as_millis() as u64));
                }
                Ok(None) => {}
                Err(err) if shows_damage(&err) => {}
                // Another writer or a full disk: a rebuild would delete a good index, under that writer too.
                Err(err) => return Err(err.into()),
            }
        }
        self.rebuild(docs)
    }

    /// Opens an index file that could not be opened before: another process may have held it. A file that is
    /// damaged stays closed, and the caller rebuilds it.
    fn reopen(&mut self) -> Result<(), MemoryError> {
        if self.conn.is_some() || !self.db_path.exists() {
            return Ok(());
        }
        let opened = super::open_and_init(&self.root, &self.db_path)
            .and_then(|conn| Ok((super::stored_state(&conn)?, conn)));
        match opened {
            Ok(((state, last_error), conn)) => {
                self.conn = Some(conn);
                self.state = state;
                self.last_error = last_error;
                Ok(())
            }
            Err(MemoryError::Sqlite(err)) if shows_damage(&err) => Ok(()),
            Err(err) => Err(err),
        }
    }
}

impl MemoryError {
    /// Whether another connection holds the index: the same call can work a moment later.
    pub fn is_index_locked(&self) -> bool {
        let Self::Sqlite(err) = self else {
            return false;
        };
        matches!(
            err.sqlite_error_code(),
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
        )
    }
}

/// Whether the index itself is wrong: damaged pages, tables or columns that are not there, values of another
/// type, or a database file that was moved away.
pub(super) fn shows_damage(err: &rusqlite::Error) -> bool {
    match err.sqlite_error() {
        None => true,
        Some(code) => {
            code.extended_code == rusqlite::ffi::SQLITE_READONLY_DBMOVED
                || matches!(
                    code.code,
                    ErrorCode::DatabaseCorrupt
                        | ErrorCode::NotADatabase
                        | ErrorCode::Unknown
                        | ErrorCode::SchemaChanged
                        | ErrorCode::TypeMismatch
                        | ErrorCode::ConstraintViolation
                )
        }
    }
}

/// Returns how many documents were written or removed, or None when a rebuild costs less. All or nothing:
/// an error leaves the index as it was.
fn write_differences(
    conn: &mut Connection,
    docs: &[IndexDoc],
) -> Result<Option<usize>, rusqlite::Error> {
    let wanted: HashMap<&str, &IndexDoc> = docs.iter().map(|d| (d.path.as_str(), d)).collect();
    let tx = conn.transaction()?;
    // The rows below cannot show a term index that no longer matches its own text.
    tx.execute(
        "INSERT INTO docs_fts (docs_fts) VALUES ('integrity-check')",
        [],
    )?;

    let mut stored: HashSet<&str> = HashSet::with_capacity(docs.len());
    let mut unwanted: Vec<String> = Vec::new();
    {
        let mut stmt =
            tx.prepare("SELECT path, kind, revision, updated_at, bytes, content FROM docs")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path = row.get_ref(0)?.as_str()?;
            let Some(doc) = wanted.get(path) else {
                unwanted.push(path.to_owned());
                continue;
            };
            if row.get_ref(1)?.as_str()? == doc.kind
                && row.get_ref(2)?.as_str()? == doc.revision
                && row.get_ref(3)?.as_str()? == doc.updated_at
                && row.get::<_, i64>(4)? == doc.bytes as i64
                && row.get_ref(5)?.as_str()? == doc.content
            {
                stored.insert(doc.path.as_str());
            }
        }
    }

    let mut searchable: HashSet<&str> = HashSet::with_capacity(docs.len());
    let mut outdated_terms: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT rowid, path, body FROM docs_fts")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path = row.get_ref(1)?.as_str()?;
            let current = match wanted.get(path) {
                Some(doc) if row.get_ref(2)?.as_str()? == doc.content => {
                    searchable.insert(doc.path.as_str())
                }
                _ => false,
            };
            if !current {
                outdated_terms.push((row.get(0)?, path.to_owned()));
            }
        }
    }

    if outdated_terms.len() > ROW_WRITES_MIN.max(docs.len() / REBUILD_SHARE) {
        return Ok(None);
    }

    let mut changed: HashSet<&str> = HashSet::new();
    for (rowid, path) in &outdated_terms {
        tx.execute("DELETE FROM docs_fts WHERE rowid = ?1", params![rowid])?;
        changed.insert(path.as_str());
    }
    for path in &unwanted {
        tx.execute("DELETE FROM docs WHERE path = ?1", params![path])?;
        changed.insert(path.as_str());
    }
    for doc in docs {
        let path = doc.path.as_str();
        if !stored.contains(path) {
            super::put_doc(&tx, doc)?;
            changed.insert(path);
        }
        if searchable.insert(path) {
            super::put_terms(&tx, doc)?;
            changed.insert(path);
        }
    }
    let changed = changed.len();
    if changed > 0 {
        tx.commit()?;
    }
    Ok(Some(changed))
}

#[cfg(test)]
#[path = "refresh_tests.rs"]
mod tests;
