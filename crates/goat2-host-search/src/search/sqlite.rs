//! The index file's SQLite connections: per-connection settings, the tokenizer check on open,
//! auto-vacuum and WAL maintenance.

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};

pub(super) const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;

/// Per-connection settings for both connections: ranking sorts and temporary b-trees stay in
/// memory, and a damaged file fails as an error the open path can recreate the cache from.
///
/// - `cell_size_check`: every b-tree page's cell sizes are checked as it is read, so a corrupt
///   page reports SQLITE_CORRUPT instead of reading past the cell.
/// - `mmap_size = 0`: reads go through read() and the page cache. With a memory map, an I/O error
///   or a file truncated under the map arrives as SIGBUS and takes the whole host down, where
///   read() returns an error.
/// - No `hard_heap_limit`: it is one limit for the whole process, shared with every other SQLite
///   database the host opens (thread store, memory, artifacts), so this cache cannot set it alone.
pub(super) fn configure_connection(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cell_size_check", true)?;
    conn.pragma_update(None, "mmap_size", 0)
}

/// The tokenizer [super::SCHEMA] gives `message_search`: substrings of any script, accents folded.
pub(super) const MESSAGE_TOKENIZER: &str = "trigram remove_diacritics 1";

/// True when an FTS5 table's `CREATE VIRTUAL TABLE` statement uses [MESSAGE_TOKENIZER], in any
/// case and spacing. A trigram table without diacritic folding would miss "fermee" in "fermée".
pub(super) fn is_trigram_table(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    let Some(at) = sql.find("tokenize") else {
        return false;
    };
    let rest = sql[at + "tokenize".len()..].trim_start();
    let Some(rest) = rest.strip_prefix('=') else {
        return false;
    };
    let rest = rest.trim_start();
    let Some(quote) = rest.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
        return false;
    };
    let value = &rest[quote.len_utf8()..];
    let Some(end) = value.find(quote) else {
        return false;
    };
    value[..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        == MESSAGE_TOKENIZER
}

pub(super) const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
pub(super) const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
pub(super) const SEARCH_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
pub(super) const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;
pub(super) const META_AUTO_VACUUM_MIGRATION_ATTEMPTED: &str = "auto_vacuum_migration_attempted";

/// Configures `auto_vacuum = INCREMENTAL` synchronously for brand-new databases (`page_count == 0`).
/// Returns `Ok(true)` if an existing database has `auto_vacuum != 2` so migration can run in the
/// background without blocking host startup.
pub(super) fn configure_auto_vacuum(conn: &Connection) -> Result<bool, rusqlite::Error> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(false);
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(false);
    }
    Ok(true)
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

/// True unless `message_search` exists with a tokenizer other than [MESSAGE_TOKENIZER].
pub(super) fn message_tokenizer_ok(conn: &Connection) -> rusqlite::Result<bool> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'message_search'",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    Ok(sql.is_none_or(|sql| is_trigram_table(&sql)))
}
