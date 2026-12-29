//! Derived SQLite FTS index for bot notes: schema setup, maintenance, sync and candidate queries.

use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::OptionalExtension;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use goat2_contracts::{ChannelListBotNotesResult, MemoryMatchKind};
use goat2_memory::MemoryError;
use rusqlite::{Connection, params};

use super::tokenize::tokenize_cjk_aware;
use super::{
    AUTO_VACUUM_MIGRATION_MAX_BYTES, BotNotesError, SQLITE_BUSY_TIMEOUT_MS,
    SQLITE_WAL_AUTOCHECKPOINT_PAGES, bot_scope_key,
};

#[derive(Debug)]
pub(super) struct IndexedNoteRow {
    pub(super) note_index: u32,
    pub(super) date: Option<String>,
    pub(super) text: String,
    pub(super) tokens: String,
}

pub(super) fn match_kind_rank(kind: MemoryMatchKind) -> u8 {
    match kind {
        MemoryMatchKind::Exact => 3,
        MemoryMatchKind::Hybrid => 2,
        MemoryMatchKind::Fts | MemoryMatchKind::Semantic => 1,
    }
}

pub(super) fn map_memory_err(err: MemoryError) -> BotNotesError {
    match err {
        MemoryError::SymlinkRefused { path } => BotNotesError::SymlinkRefused { path },
        other => BotNotesError::Memory(other),
    }
}

pub(super) fn is_corruption_error(err: &BotNotesError) -> bool {
    let BotNotesError::Sqlite(sql_err) = err else {
        return false;
    };
    match sql_err {
        rusqlite::Error::SqliteFailure(code, _) => matches!(
            code.code,
            rusqlite::ErrorCode::DatabaseCorrupt
                | rusqlite::ErrorCode::NotADatabase
                | rusqlite::ErrorCode::SchemaChanged
        ),
        _ => false,
    }
}

pub(super) fn is_db_moved_error(err: &BotNotesError) -> bool {
    let BotNotesError::Sqlite(rusqlite::Error::SqliteFailure(code, _)) = err else {
        return false;
    };
    code.extended_code == rusqlite::ffi::SQLITE_READONLY_DBMOVED
}

pub(super) fn remove_sqlite_files(db_path: &Path) {
    let base = db_path.as_os_str();
    for suffix in ["", "-wal", "-shm"] {
        let mut target = base.to_os_string();
        target.push(suffix);
        let _ = fs::remove_file(PathBuf::from(target));
    }
}

static LEGACY_AUTO_VACUUM_ATTEMPTED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn mark_legacy_auto_vacuum_attempted(db_path: &Path) -> bool {
    let set = LEGACY_AUTO_VACUUM_ATTEMPTED.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = set.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.insert(db_path.to_path_buf())
}

pub(super) fn configure_auto_vacuum(
    conn: &Connection,
    db_path: &Path,
) -> Result<(), rusqlite::Error> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(());
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(());
    }
    if !mark_legacy_auto_vacuum_attempted(db_path) {
        return Ok(());
    }
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    if db_bytes <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
        let _ = conn.busy_timeout(Duration::ZERO);
        let migrate_res = conn
            .pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .and_then(|()| conn.execute_batch("VACUUM;"));
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        if let Err(err) = migrate_res {
            tracing::warn!(
                target: "goat2_host_memory::memory::bot_notes",
                path = %db_path.display(),
                error = %err,
                "bot_notes legacy auto_vacuum VACUUM skipped; will retry on next restart"
            );
        }
    }
    Ok(())
}

pub(super) fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    // PRAGMA incremental_vacuum(N) treats N <= 0 as a full freelist vacuum, so guard N > 0.
    // It yields one row per freed page; step through all rows so up to N pages are reclaimed.
    if vacuum_pages > 0
        && let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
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

const BOT_NOTES_JOURNAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

pub(super) fn open_and_init_db(db_path: &Path) -> Result<Connection, BotNotesError> {
    let conn = Connection::open(db_path)?;
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
    let journal = Journal::prepare(&conn, "bot-notes")?;
    configure_auto_vacuum(&conn, db_path)?;
    journal.apply(&conn, "NORMAL")?;
    conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
    conn.pragma_update(
        None,
        "journal_size_limit",
        BOT_NOTES_JOURNAL_SIZE_LIMIT_BYTES,
    )?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "mmap_size", 0)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bot_note_meta (
            bot_id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            revision TEXT,
            total_notes INTEGER NOT NULL,
            active_notes INTEGER NOT NULL,
            updated_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS bot_note_rows (
            bot_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            note_index INTEGER NOT NULL,
            date TEXT,
            text TEXT NOT NULL,
            tokens TEXT NOT NULL,
            PRIMARY KEY (bot_id, note_index)
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS bot_note_fts USING fts5(
            bot_id UNINDEXED,
            scope UNINDEXED,
            note_index UNINDEXED,
            text,
            tokens,
            tokenize = 'trigram'
         );",
    )?;
    Ok(conn)
}

pub(super) fn sync_bot_index_locked(
    conn: &mut Connection,
    bot_id: &str,
    listed: &ChannelListBotNotesResult,
) -> Result<bool, BotNotesError> {
    let scope = bot_scope_key(bot_id);
    let total_notes = listed.notes.len() as i64;
    let active_notes = listed
        .notes
        .iter()
        .filter(|note| note.replaced_by.is_none())
        .count() as i64;

    let existing: Option<(Option<String>, i64, i64)> = conn
        .prepare_cached(
            "SELECT revision, total_notes, active_notes
             FROM bot_note_meta
             WHERE bot_id = ?1 AND scope = ?2",
        )?
        .query_row(params![bot_id, scope], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;

    if let Some((rev, total, active)) = existing
        && rev == listed.revision
        && total == total_notes
        && active == active_notes
    {
        return Ok(false);
    }

    let now = crate::util::now_rfc3339();
    let tx = conn.transaction()?;
    tx.prepare_cached("DELETE FROM bot_note_fts WHERE bot_id = ?1")?
        .execute(params![bot_id])?;
    tx.prepare_cached("DELETE FROM bot_note_rows WHERE bot_id = ?1")?
        .execute(params![bot_id])?;

    {
        let mut ins_row = tx.prepare_cached(
            "INSERT INTO bot_note_rows (bot_id, scope, note_index, date, text, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let mut ins_fts = tx.prepare_cached(
            "INSERT INTO bot_note_fts (bot_id, scope, note_index, text, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for note in listed
            .notes
            .iter()
            .filter(|note| note.replaced_by.is_none())
        {
            let tokens = tokenize_cjk_aware(&note.text).join(" ");
            let note_index = i64::from(note.index);
            ins_row.execute(params![
                bot_id, scope, note_index, note.date, note.text, tokens
            ])?;
            ins_fts.execute(params![bot_id, scope, note_index, note.text, tokens])?;
        }
    }

    tx.prepare_cached(
        "INSERT INTO bot_note_meta (bot_id, scope, revision, total_notes, active_notes, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(bot_id) DO UPDATE SET
            scope = excluded.scope,
            revision = excluded.revision,
            total_notes = excluded.total_notes,
            active_notes = excluded.active_notes,
            updated_at = excluded.updated_at",
    )?
    .execute(params![
        bot_id,
        scope,
        listed.revision,
        total_notes,
        active_notes,
        now
    ])?;

    tx.commit()?;
    Ok(true)
}

pub(super) fn load_bot_rows(
    conn: &Connection,
    bot_id: &str,
    scope: &str,
) -> Result<Vec<IndexedNoteRow>, BotNotesError> {
    let mut stmt = conn.prepare_cached(
        "SELECT note_index, date, text, tokens
         FROM bot_note_rows
         WHERE bot_id = ?1 AND scope = ?2
         ORDER BY note_index ASC",
    )?;
    let rows = stmt
        .query_map(params![bot_id, scope], |row| {
            let idx: i64 = row.get(0)?;
            Ok(IndexedNoteRow {
                note_index: u32::try_from(idx).unwrap_or(0),
                date: row.get(1)?,
                text: row.get(2)?,
                tokens: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn build_fts_query(raw_lower: &str, query_tokens: &[String]) -> Option<String> {
    let mut terms = BTreeSet::new();
    if raw_lower.chars().count() >= 3 {
        terms.insert(raw_lower.to_owned());
    }
    for tok in query_tokens {
        if tok.chars().count() >= 3 {
            terms.insert(tok.clone());
        }
    }
    if terms.is_empty() {
        return None;
    }
    let expr = terms
        .into_iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    Some(expr)
}

fn escape_like_term(term: &str) -> String {
    term.chars()
        .flat_map(|ch| match ch {
            '\\' => ['\\', '\\'],
            '%' => ['\\', '%'],
            '_' => ['\\', '_'],
            other => [other, '\0'],
        })
        .filter(|ch| *ch != '\0')
        .collect()
}

fn short_like_terms(raw_lower: &str, query_tokens: &[String]) -> BTreeSet<String> {
    let mut terms = BTreeSet::new();
    if matches!(raw_lower.chars().count(), 1 | 2) {
        terms.insert(raw_lower.to_owned());
    }
    for token in query_tokens {
        if matches!(token.chars().count(), 1 | 2) {
            terms.insert(token.clone());
        }
    }
    terms
}

fn query_like_candidates(
    conn: &Connection,
    bot_id: &str,
    scope: &str,
    raw_lower: &str,
    query_tokens: &[String],
) -> HashMap<u32, f64> {
    let terms = short_like_terms(raw_lower, query_tokens);
    if terms.is_empty() {
        return HashMap::new();
    }
    let clauses = std::iter::repeat_n(
        "(lower(text) LIKE ? ESCAPE '\\' OR lower(tokens) LIKE ? ESCAPE '\\')",
        terms.len(),
    )
    .collect::<Vec<_>>()
    .join(" OR ");
    let sql = format!(
        "SELECT note_index FROM bot_note_rows
         WHERE bot_id = ? AND scope = ? AND ({clauses})
         ORDER BY note_index ASC LIMIT 128"
    );
    let mut args = vec![bot_id.to_owned(), scope.to_owned()];
    for term in terms {
        let pattern = format!("%{}%", escape_like_term(&term));
        args.push(pattern.clone());
        args.push(pattern);
    }
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return HashMap::new();
    };
    let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(args.iter()), |row| {
        let idx: i64 = row.get(0)?;
        Ok(u32::try_from(idx).unwrap_or(0))
    }) else {
        return HashMap::new();
    };

    rows.flatten().map(|idx| (idx, -1.0)).collect()
}

pub(super) fn query_fts_candidates(
    conn: &Connection,
    bot_id: &str,
    scope: &str,
    raw_lower: &str,
    query_tokens: &[String],
) -> HashMap<u32, f64> {
    let mut out = HashMap::new();
    if let Some(fts_expr) = build_fts_query(raw_lower, query_tokens)
        && let Ok(mut stmt) = conn.prepare_cached(
            "SELECT note_index, bm25(bot_note_fts) AS rank
             FROM bot_note_fts
             WHERE bot_note_fts MATCH ?1 AND bot_id = ?2 AND scope = ?3
             ORDER BY rank ASC
             LIMIT 128",
        )
        && let Ok(rows) = stmt.query_map(params![fts_expr, bot_id, scope], |row| {
            let idx: i64 = row.get(0)?;
            let rank: f64 = row.get(1)?;
            Ok((u32::try_from(idx).unwrap_or(0), rank))
        })
    {
        for (idx, rank) in rows.flatten() {
            out.entry(idx)
                .and_modify(|existing: &mut f64| {
                    if rank.partial_cmp(existing) == Some(Ordering::Less) {
                        *existing = rank;
                    }
                })
                .or_insert(rank);
        }
    }
    for (idx, rank) in query_like_candidates(conn, bot_id, scope, raw_lower, query_tokens) {
        out.entry(idx)
            .and_modify(|existing: &mut f64| {
                if rank.partial_cmp(existing) == Some(Ordering::Less) {
                    *existing = rank;
                }
            })
            .or_insert(rank);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_tokens_use_a_scope_isolated_like_fallback() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE bot_note_rows (
                bot_id TEXT NOT NULL,
                scope TEXT NOT NULL,
                note_index INTEGER NOT NULL,
                text TEXT NOT NULL,
                tokens TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE bot_note_fts USING fts5(
                bot_id UNINDEXED,
                scope UNINDEXED,
                note_index UNINDEXED,
                text,
                tokens,
                tokenize = 'trigram'
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bot_note_rows (bot_id, scope, note_index, text, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params!["alpha", "bot:alpha", 1, "EU deploy", "eu deploy"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bot_note_rows (bot_id, scope, note_index, text, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params!["beta", "bot:beta", 2, "EU deploy", "eu deploy"],
        )
        .unwrap();

        let candidates = query_fts_candidates(&conn, "alpha", "bot:alpha", "eu", &["eu".into()]);
        assert!(candidates.contains_key(&1));
        assert!(!candidates.contains_key(&2));
    }
}
