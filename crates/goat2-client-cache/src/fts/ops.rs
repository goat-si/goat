//! Pure SQLite FTS5 search, index rebuild, and integrity-check operations over `shell_cards_fts`.

use rusqlite::{Connection, types::Value};

use crate::error::CacheError;
use crate::fts::escape::build_safe_fts_query;
use crate::fts::{DEFAULT_FTS_LIMIT, FtsHit, FtsSearchQuery, MAX_FTS_LIMIT};

/// Executes a safe, bounded top-K FTS5 search over `shell_cards_fts`, ranked by weighted BM25
/// (`title` 10.0, `subtitle` 4.0, `project_id` 2.0) with recency tie-breaking.
pub fn search_shell_cards(
    conn: &Connection,
    query: &FtsSearchQuery,
) -> Result<Vec<FtsHit>, CacheError> {
    let Some(fts_expr) = build_safe_fts_query(&query.query) else {
        return Ok(Vec::new());
    };
    let limit = i64::from(
        query
            .limit
            .unwrap_or(DEFAULT_FTS_LIMIT)
            .clamp(1, MAX_FTS_LIMIT),
    );

    let mut clauses: Vec<&'static str> = vec!["shell_cards_fts MATCH ?"];
    let mut params_vec: Vec<Value> = vec![Value::Text(fts_expr)];

    if let Some(env_id) = &query.environment_id {
        if env_id.is_empty() {
            return Err(CacheError::InvalidInput(
                "fts environment_id filter cannot be empty".into(),
            ));
        }
        clauses.push("c.environment_id = ?");
        params_vec.push(Value::Text(env_id.clone()));
    }
    if let Some(kind) = &query.kind {
        if kind.is_empty() {
            return Err(CacheError::InvalidInput(
                "fts kind filter cannot be empty".into(),
            ));
        }
        clauses.push("c.kind = ?");
        params_vec.push(Value::Text(kind.clone()));
    }
    if query.owned_only {
        clauses.push("c.owned = 1");
    }

    let sql = format!(
        "SELECT c.environment_id, c.thread_id, c.kind, c.title, c.subtitle, c.sort_ts_ms
         FROM shell_cards_fts
         JOIN shell_cards AS c ON c.rowid = shell_cards_fts.rowid
         WHERE {}
         ORDER BY bm25(shell_cards_fts, 10.0, 4.0, 2.0) ASC, c.sort_ts_ms DESC, c.thread_id DESC
         LIMIT ?",
        clauses.join(" AND ")
    );
    params_vec.push(Value::Integer(limit));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |row| {
        Ok(FtsHit {
            environment_id: row.get(0)?,
            thread_id: row.get(1)?,
            kind: row.get(2)?,
            title: row.get(3)?,
            subtitle: row.get(4)?,
            sort_ts_ms: row.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Rebuilds the external-content FTS5 index from `shell_cards`.
pub fn rebuild_fts_index(conn: &Connection) -> Result<(), CacheError> {
    conn.execute(
        "INSERT INTO shell_cards_fts(shell_cards_fts) VALUES('rebuild')",
        [],
    )?;
    Ok(())
}

/// Runs SQLite FTS5's external-content integrity check (`rank = 1`) verifying every indexed
/// entry against the backing `shell_cards` content table.
pub fn verify_fts_integrity(conn: &Connection) -> Result<(), CacheError> {
    conn.execute(
        "INSERT INTO shell_cards_fts(shell_cards_fts, rank) VALUES('integrity-check', 1)",
        [],
    )?;
    Ok(())
}
