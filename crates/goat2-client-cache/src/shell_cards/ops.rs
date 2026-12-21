//! Pure SQLite operations for `shell_cards` (keyset paging, counts, delta upsert/prune, atomic sync).

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params, types::Value};

use crate::error::CacheError;
use crate::shell_cards::{
    DEFAULT_SHELL_CARD_LIMIT, MAX_SHELL_CARD_BATCH_OPS, MAX_SHELL_CARD_JSON_BYTES,
    MAX_SHELL_CARD_LIMIT, ShellCardBucketCount, ShellCardCountFilter, ShellCardCounts,
    ShellCardCursor, ShellCardDelta, ShellCardPage, ShellCardPageQuery, ShellCardQuery,
    ShellCardRecord, ShellCardSyncReport, ShellCardUpsert,
};

fn validate_non_empty(field: &str, value: &str) -> Result<(), CacheError> {
    if value.is_empty() {
        return Err(CacheError::InvalidInput(format!(
            "shell card {field} cannot be empty"
        )));
    }
    Ok(())
}

fn validate_card(card: &ShellCardUpsert) -> Result<(), CacheError> {
    validate_non_empty("environment_id", &card.environment_id)?;
    validate_non_empty("thread_id", &card.thread_id)?;
    validate_non_empty("kind", &card.kind)?;
    if card.json_blob.len() > MAX_SHELL_CARD_JSON_BYTES {
        return Err(CacheError::InvalidInput(format!(
            "shell card json_blob ({} bytes) exceeds MAX_SHELL_CARD_JSON_BYTES ({MAX_SHELL_CARD_JSON_BYTES})",
            card.json_blob.len()
        )));
    }
    Ok(())
}

fn map_upsert_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ShellCardUpsert> {
    Ok(ShellCardUpsert {
        environment_id: row.get(0)?,
        thread_id: row.get(1)?,
        kind: row.get(2)?,
        title: row.get(3)?,
        subtitle: row.get(4)?,
        project_id: row.get(5)?,
        status: row.get(6)?,
        owned: row.get::<_, i64>(7)? != 0,
        unread_count: u32::try_from(row.get::<_, i64>(8)?.max(0)).unwrap_or(u32::MAX),
        sort_ts_ms: row.get(9)?,
        json_blob: row.get(10)?,
    })
}

/// Fetches a single shell card by `(environment_id, thread_id)`.
pub fn get_card(
    conn: &Connection,
    environment_id: &str,
    thread_id: &str,
) -> Result<Option<ShellCardUpsert>, CacheError> {
    validate_non_empty("environment_id", environment_id)?;
    validate_non_empty("thread_id", thread_id)?;
    let mut stmt = conn.prepare_cached(
        "SELECT environment_id, thread_id, kind, title, subtitle, project_id, status, owned,
                unread_count, sort_ts_ms, json_blob
         FROM shell_cards
         WHERE environment_id = ?1 AND thread_id = ?2",
    )?;
    let row = stmt
        .query_row(params![environment_id, thread_id], map_upsert_row)
        .optional()?;
    Ok(row)
}

/// Upserts a batch of shell cards using `ON CONFLICT DO UPDATE` (preserving `rowid` for FTS5 triggers)
/// with a SQLite `WHERE` change-guard so identical unchanged cards execute 0 row writes and 0 triggers.
/// Returns the count of rows actually inserted or modified.
pub fn upsert_cards(conn: &Connection, cards: &[ShellCardUpsert]) -> Result<u64, CacheError> {
    if cards.is_empty() {
        return Ok(0);
    }
    if cards.len() > MAX_SHELL_CARD_BATCH_OPS {
        return Err(CacheError::InvalidInput(format!(
            "shell card upsert batch ({}) exceeds MAX_SHELL_CARD_BATCH_OPS ({MAX_SHELL_CARD_BATCH_OPS})",
            cards.len()
        )));
    }
    for card in cards {
        validate_card(card)?;
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO shell_cards (
            environment_id, thread_id, kind, title, subtitle, project_id,
            status, owned, unread_count, sort_ts_ms, json_blob
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (environment_id, thread_id) DO UPDATE SET
            kind = excluded.kind,
            title = excluded.title,
            subtitle = excluded.subtitle,
            project_id = excluded.project_id,
            status = excluded.status,
            owned = excluded.owned,
            unread_count = excluded.unread_count,
            sort_ts_ms = excluded.sort_ts_ms,
            json_blob = excluded.json_blob
         WHERE shell_cards.kind IS NOT excluded.kind
            OR shell_cards.title IS NOT excluded.title
            OR shell_cards.subtitle IS NOT excluded.subtitle
            OR shell_cards.project_id IS NOT excluded.project_id
            OR shell_cards.status IS NOT excluded.status
            OR shell_cards.owned IS NOT excluded.owned
            OR shell_cards.unread_count IS NOT excluded.unread_count
            OR shell_cards.sort_ts_ms IS NOT excluded.sort_ts_ms
            OR shell_cards.json_blob IS NOT excluded.json_blob",
    )?;
    let mut upserted = 0u64;
    for card in cards {
        let changed = stmt.execute(params![
            card.environment_id,
            card.thread_id,
            card.kind,
            card.title,
            card.subtitle,
            card.project_id,
            card.status,
            i64::from(card.owned),
            i64::from(card.unread_count),
            card.sort_ts_ms,
            card.json_blob,
        ])?;
        upserted += u64::try_from(changed).unwrap_or(0);
    }
    Ok(upserted)
}

/// Deletes a single shell card by `(environment_id, thread_id)`.
pub fn delete_card(
    conn: &Connection,
    environment_id: &str,
    thread_id: &str,
) -> Result<bool, CacheError> {
    validate_non_empty("environment_id", environment_id)?;
    validate_non_empty("thread_id", thread_id)?;
    let mut stmt = conn
        .prepare_cached("DELETE FROM shell_cards WHERE environment_id = ?1 AND thread_id = ?2")?;
    let changed = stmt.execute(params![environment_id, thread_id])?;
    Ok(changed > 0)
}

/// Prunes cards in `environment_id` strictly older than `before_ts_ms`.
pub fn prune_environment_before(
    conn: &Connection,
    environment_id: &str,
    before_ts_ms: i64,
) -> Result<u64, CacheError> {
    validate_non_empty("environment_id", environment_id)?;
    let mut stmt = conn
        .prepare_cached("DELETE FROM shell_cards WHERE environment_id = ?1 AND sort_ts_ms < ?2")?;
    let changed = stmt.execute(params![environment_id, before_ts_ms])?;
    Ok(u64::try_from(changed).unwrap_or(u64::MAX))
}

/// Applies delta upserts, explicit deletes, and optional age-based pruning inside the active tx.
pub fn apply_delta(
    conn: &Connection,
    delta: &ShellCardDelta,
) -> Result<ShellCardSyncReport, CacheError> {
    let total_ops = delta.upserts.len().saturating_add(delta.deletes.len());
    if total_ops > MAX_SHELL_CARD_BATCH_OPS {
        return Err(CacheError::InvalidInput(format!(
            "shell card delta ({total_ops} ops) exceeds MAX_SHELL_CARD_BATCH_OPS ({MAX_SHELL_CARD_BATCH_OPS})"
        )));
    }
    let upserted = upsert_cards(conn, &delta.upserts)?;
    let mut deleted = 0u64;
    if !delta.deletes.is_empty() {
        let mut del_stmt = conn.prepare_cached(
            "DELETE FROM shell_cards WHERE environment_id = ?1 AND thread_id = ?2",
        )?;
        for key in &delta.deletes {
            validate_non_empty("environment_id", &key.environment_id)?;
            validate_non_empty("thread_id", &key.thread_id)?;
            let changed = del_stmt.execute(params![key.environment_id, key.thread_id])?;
            deleted += u64::try_from(changed).unwrap_or(0);
        }
    }
    let pruned = match (&delta.prune_environment_id, delta.prune_before_ts_ms) {
        (Some(env_id), Some(before_ts)) => prune_environment_before(conn, env_id, before_ts)?,
        _ => 0,
    };
    Ok(ShellCardSyncReport {
        upserted,
        deleted,
        pruned,
    })
}

/// Atomically syncs an environment's cards (optionally scoped to one `kind`), upserting incoming
/// cards and pruning any previously persisted cards for that environment missing from `cards`.
pub fn sync_environment_atomic(
    conn: &Connection,
    environment_id: &str,
    kind_filter: Option<&str>,
    cards: &[ShellCardUpsert],
) -> Result<ShellCardSyncReport, CacheError> {
    validate_non_empty("environment_id", environment_id)?;
    if let Some(kind) = kind_filter {
        validate_non_empty("kind", kind)?;
    }
    if cards.len() > MAX_SHELL_CARD_BATCH_OPS {
        return Err(CacheError::InvalidInput(format!(
            "shell card sync batch ({}) exceeds MAX_SHELL_CARD_BATCH_OPS ({MAX_SHELL_CARD_BATCH_OPS})",
            cards.len()
        )));
    }
    let mut keep_ids = HashSet::with_capacity(cards.len());
    for card in cards {
        validate_card(card)?;
        if card.environment_id != environment_id {
            return Err(CacheError::InvalidInput(format!(
                "card environment_id {:?} does not match sync target {:?}",
                card.environment_id, environment_id
            )));
        }
        if let Some(kind) = kind_filter
            && card.kind != kind
        {
            return Err(CacheError::InvalidInput(format!(
                "card kind {:?} does not match sync kind filter {:?}",
                card.kind, kind
            )));
        }
        keep_ids.insert(card.thread_id.as_str());
    }

    let upserted = upsert_cards(conn, cards)?;

    let existing_ids: Vec<String> = match kind_filter {
        Some(kind) => {
            let mut stmt = conn.prepare_cached(
                "SELECT thread_id FROM shell_cards WHERE environment_id = ?1 AND kind = ?2",
            )?;
            let rows = stmt.query_map(params![environment_id, kind], |row| row.get(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        }
        None => {
            let mut stmt =
                conn.prepare_cached("SELECT thread_id FROM shell_cards WHERE environment_id = ?1")?;
            let rows = stmt.query_map(params![environment_id], |row| row.get(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        }
    };

    let mut pruned = 0u64;
    let mut del_stmt = conn
        .prepare_cached("DELETE FROM shell_cards WHERE environment_id = ?1 AND thread_id = ?2")?;
    for thread_id in existing_ids {
        if !keep_ids.contains(thread_id.as_str()) {
            let changed = del_stmt.execute(params![environment_id, thread_id])?;
            pruned += u64::try_from(changed).unwrap_or(0);
        }
    }
    Ok(ShellCardSyncReport {
        upserted,
        deleted: 0,
        pruned,
    })
}

/// Simple `M1-0` `ShellCardQuery` projection returning `Vec<ShellCardRecord>`.
pub fn query_cards(
    conn: &Connection,
    query: &ShellCardQuery,
) -> Result<Vec<ShellCardRecord>, CacheError> {
    let page = query_page_keyset(
        conn,
        &ShellCardPageQuery {
            environment_id: query.environment_id.clone(),
            kind: query.kind.clone(),
            status: None,
            owned_only: false,
            cursor: None,
            limit: query.limit,
        },
    )?;
    Ok(page.items.into_iter().map(|c| c.to_record()).collect())
}

/// O(page) keyset-paginated query ordered by `(sort_ts_ms DESC, thread_id DESC, environment_id DESC)`.
pub fn query_page_keyset(
    conn: &Connection,
    query: &ShellCardPageQuery,
) -> Result<ShellCardPage, CacheError> {
    let limit = query
        .limit
        .unwrap_or(DEFAULT_SHELL_CARD_LIMIT)
        .clamp(1, MAX_SHELL_CARD_LIMIT);
    let fetch_limit = i64::from(limit) + 1;

    let mut clauses: Vec<&'static str> = Vec::new();
    let mut params_vec: Vec<Value> = Vec::new();

    if let Some(env_id) = &query.environment_id {
        validate_non_empty("environment_id", env_id)?;
        clauses.push("environment_id = ?");
        params_vec.push(Value::Text(env_id.clone()));
    }
    if let Some(kind) = &query.kind {
        validate_non_empty("kind", kind)?;
        clauses.push("kind = ?");
        params_vec.push(Value::Text(kind.clone()));
    }
    if let Some(status) = &query.status {
        validate_non_empty("status", status)?;
        clauses.push("status = ?");
        params_vec.push(Value::Text(status.clone()));
    }
    if query.owned_only {
        clauses.push("owned = 1");
    }
    if let Some(cursor) = &query.cursor {
        validate_non_empty("cursor.thread_id", &cursor.thread_id)?;
        match (&query.environment_id, &cursor.environment_id) {
            (Some(_), _) | (None, None) => {
                clauses.push("(sort_ts_ms, thread_id) < (?, ?)");
                params_vec.push(Value::Integer(cursor.updated_at_ms));
                params_vec.push(Value::Text(cursor.thread_id.clone()));
            }
            (None, Some(cursor_env)) => {
                validate_non_empty("cursor.environment_id", cursor_env)?;
                clauses.push("(sort_ts_ms, thread_id, environment_id) < (?, ?, ?)");
                params_vec.push(Value::Integer(cursor.updated_at_ms));
                params_vec.push(Value::Text(cursor.thread_id.clone()));
                params_vec.push(Value::Text(cursor_env.clone()));
            }
        }
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT environment_id, thread_id, kind, title, subtitle, project_id, status, owned,
                unread_count, sort_ts_ms, json_blob
         FROM shell_cards
         {where_sql}
         ORDER BY sort_ts_ms DESC, thread_id DESC, environment_id DESC
         LIMIT ?"
    );
    params_vec.push(Value::Integer(fetch_limit));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), map_upsert_row)?;
    let mut items = Vec::with_capacity((limit as usize) + 1);
    for row in rows {
        items.push(row?);
    }

    let has_more = items.len() > limit as usize;
    if has_more {
        items.truncate(limit as usize);
    }
    let next_cursor = if has_more {
        items.last().map(|last| ShellCardCursor {
            updated_at_ms: last.sort_ts_ms,
            thread_id: last.thread_id.clone(),
            environment_id: Some(last.environment_id.clone()),
        })
    } else {
        None
    };

    Ok(ShellCardPage {
        items,
        next_cursor,
        has_more,
    })
}

/// Computes per-machine, per-status, per-kind, owned-only, and unread counts over `shell_cards`.
pub fn counts(
    conn: &Connection,
    filter: &ShellCardCountFilter,
) -> Result<ShellCardCounts, CacheError> {
    let mut clauses: Vec<&'static str> = Vec::new();
    let mut base_params: Vec<Value> = Vec::new();
    if let Some(env_id) = &filter.environment_id {
        validate_non_empty("environment_id", env_id)?;
        clauses.push("environment_id = ?");
        base_params.push(Value::Text(env_id.clone()));
    }
    if let Some(kind) = &filter.kind {
        validate_non_empty("kind", kind)?;
        clauses.push("kind = ?");
        base_params.push(Value::Text(kind.clone()));
    }
    if filter.owned_only {
        clauses.push("owned = 1");
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let totals_sql = format!(
        "SELECT COUNT(*), COALESCE(SUM(owned), 0), COALESCE(SUM(unread_count), 0)
         FROM shell_cards {where_sql}"
    );
    let (total, owned_total, unread_total): (u64, u64, u64) = conn.query_row(
        &totals_sql,
        rusqlite::params_from_iter(base_params.clone()),
        |row| {
            Ok((
                u64::try_from(row.get::<_, i64>(0)?.max(0)).unwrap_or(0),
                u64::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
                u64::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
            ))
        },
    )?;

    let by_environment = grouped_counts(conn, "environment_id", &where_sql, &base_params)?;
    let by_status = grouped_counts(conn, "status", &where_sql, &base_params)?;
    let by_kind = grouped_counts(conn, "kind", &where_sql, &base_params)?;

    Ok(ShellCardCounts {
        total,
        owned_total,
        unread_total,
        by_environment,
        by_status,
        by_kind,
    })
}

fn grouped_counts(
    conn: &Connection,
    column: &'static str,
    where_sql: &str,
    base_params: &[Value],
) -> Result<Vec<ShellCardBucketCount>, CacheError> {
    let sql = format!(
        "SELECT {column}, COUNT(*), COALESCE(SUM(unread_count), 0)
         FROM shell_cards
         {where_sql}
         GROUP BY {column}
         ORDER BY {column} ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params_from_iter(base_params.iter().cloned()),
        |row| {
            Ok(ShellCardBucketCount {
                key: row.get(0)?,
                count: u64::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
                unread_total: u64::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
            })
        },
    )?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
