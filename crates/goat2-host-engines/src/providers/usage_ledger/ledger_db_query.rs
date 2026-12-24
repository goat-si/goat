//! Streamed, exact-order deduplication over the SQLite usage ledger (PERF-P1-02).
//!
//! The in-memory ledger fed `deduplicate_events` the events of active files (by key), archived
//! cursors (in order) and direct records, merging every event that repeats a dedup key into its first
//! occurrence. This module produces the same sequence from SQLite without holding it: each row gets the
//! legacy position `rank << 32 | seq`; pass 1 merges each dedup group (walking the dedup index) into a
//! TEMP table at the group's first position; pass 2 merges that table with the unkeyed rows in position
//! order. Rust memory is one dedup group.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use chrono::DateTime;
use rusqlite::{Connection, Row, params};

use super::scanner::{NEVER_CANCELLED, is_cancelled};
use super::types::{TokenCounts, UsageEvent, UsageProvider};

fn cancelled_sql_error() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
        Some("usage ledger scan cancelled".to_owned()),
    )
}

/// Event columns in storage order (after `cursor_id, seq`).
pub(super) const EVENT_COLUMNS: &str = "provider, model, session_id, dedup_key, ts_secs, ts_nanos, \
     input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens, \
     cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd, \
     credential_header_id";

/// Which events count as duplicates of each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Grouping {
    /// Same provider and dedup key (snapshots, `deduplicate_events`).
    ProviderAndKey,
    /// Same dedup key, any provider (archive compaction).
    KeyOnly,
}

fn provider_from_str(raw: &str) -> Option<UsageProvider> {
    Some(match raw {
        "codex" => UsageProvider::Codex,
        "claude" => UsageProvider::Claude,
        "gemini" => UsageProvider::Gemini,
        "antigravity" => UsageProvider::Antigravity,
        "opencode" => UsageProvider::OpenCode,
        "cursor" => UsageProvider::Cursor,
        "grok" => UsageProvider::Grok,
        "pi" => UsageProvider::Pi,
        "omo" => UsageProvider::Omo,
        "other" => UsageProvider::Other,
        _ => return None,
    })
}

fn bad_value(col: usize, what: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        col,
        rusqlite::types::Type::Text,
        format!("invalid stored usage event {what}").into(),
    )
}

fn to_u64(v: i64) -> u64 {
    u64::from_ne_bytes(v.to_ne_bytes())
}

/// Decodes the [`EVENT_COLUMNS`] starting at column `at`.
pub(super) fn read_event(row: &Row<'_>, at: usize) -> rusqlite::Result<UsageEvent> {
    let provider: String = row.get(at)?;
    let provider = provider_from_str(&provider).ok_or_else(|| bad_value(at, "provider"))?;
    let secs: Option<i64> = row.get(at + 4)?;
    let nanos: Option<i64> = row.get(at + 5)?;
    let timestamp = match secs {
        None => None,
        Some(secs) => {
            let nanos =
                u32::try_from(nanos.unwrap_or(0)).map_err(|_| bad_value(at + 5, "nanos"))?;
            Some(
                DateTime::from_timestamp(secs, nanos)
                    .ok_or_else(|| bad_value(at + 4, "timestamp"))?,
            )
        }
    };
    Ok(UsageEvent {
        provider,
        model: row.get(at + 1)?,
        session_id: row.get(at + 2)?,
        dedup_key: row.get(at + 3)?,
        timestamp,
        tokens: TokenCounts {
            input_tokens: to_u64(row.get(at + 6)?),
            cache_read_tokens: to_u64(row.get(at + 7)?),
            cache_write_tokens: to_u64(row.get(at + 8)?),
            cache_write_5m_tokens: row.get::<_, Option<i64>>(at + 9)?.map(to_u64),
            cache_write_1h_tokens: row.get::<_, Option<i64>>(at + 10)?.map(to_u64),
            output_tokens: to_u64(row.get(at + 11)?),
            reasoning_tokens: to_u64(row.get(at + 12)?),
        },
        reported_cost_usd: row.get(at + 13)?,
        accepted: true,
        credential_header_id: row.get(at + 14)?,
    })
}

fn position(rank: usize, seq: i64) -> rusqlite::Result<i64> {
    let rank = i64::try_from(rank)
        .ok()
        .filter(|r| *r < (1 << 31))
        .ok_or_else(|| bad_value(0, "rank"))?;
    if !(0..(1i64 << 32)).contains(&seq) {
        return Err(bad_value(1, "sequence"));
    }
    Ok((rank << 32) | seq)
}

fn insert_merged(conn: &Connection, pos: i64, ev: &UsageEvent) -> rusqlite::Result<()> {
    let t = &ev.tokens;
    let as_i64 = |v: u64| i64::from_ne_bytes(v.to_ne_bytes());
    conn.prepare_cached(&format!(
        "INSERT INTO temp.usage_dedup (pos, {EVENT_COLUMNS}) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
    ))?
    .execute(params![
        pos,
        ev.provider.as_str(),
        ev.model,
        ev.session_id,
        ev.dedup_key,
        ev.timestamp.map(|ts| ts.timestamp()),
        ev.timestamp
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        as_i64(t.input_tokens),
        as_i64(t.cache_read_tokens),
        as_i64(t.cache_write_tokens),
        t.cache_write_5m_tokens.map(as_i64),
        t.cache_write_1h_tokens.map(as_i64),
        as_i64(t.output_tokens),
        as_i64(t.reasoning_tokens),
        ev.reported_cost_usd,
        ev.credential_header_id,
    ])?;
    Ok(())
}

/// Merges one dedup group (any order) at its first position, the way `deduplicate_events` does.
fn flush_group(conn: &Connection, group: &mut Vec<(i64, UsageEvent)>) -> rusqlite::Result<()> {
    if group.is_empty() {
        return Ok(());
    }
    group.sort_by_key(|(pos, _)| *pos);
    let mut members = group.drain(..);
    let (pos, mut merged) = members.next().expect("non-empty group");
    for (_, ev) in members {
        merged.merge_duplicate(&ev);
    }
    insert_merged(conn, pos, &merged)
}

/// Feeds `f` the deduplicated events of `scope` (cursor ids in rank order; `None` = every stored cursor
/// in legacy order) followed by `direct` events, in exactly the order and with exactly the merged values
/// of `deduplicate_events` over the same raw sequence. With `skip_kept`, dedup keys present in TEMP
/// table `usage_kept` are dropped (archive compaction). Runs inside the caller's transaction.
pub(super) fn visit_deduped(
    conn: &Connection,
    scope: Option<&[i64]>,
    direct: &[UsageEvent],
    grouping: Grouping,
    skip_kept: bool,
    f: &mut dyn FnMut(&UsageEvent),
) -> rusqlite::Result<()> {
    visit_deduped_cancellable(
        conn,
        scope,
        direct,
        grouping,
        skip_kept,
        &NEVER_CANCELLED,
        f,
    )
}

pub(super) fn visit_deduped_cancellable(
    conn: &Connection,
    scope: Option<&[i64]>,
    direct: &[UsageEvent],
    grouping: Grouping,
    skip_kept: bool,
    cancel: &AtomicBool,
    f: &mut dyn FnMut(&UsageEvent),
) -> rusqlite::Result<()> {
    if is_cancelled(cancel) {
        return Err(cancelled_sql_error());
    }
    let ids: Vec<i64> = match scope {
        Some(ids) => ids.to_vec(),
        None => {
            let mut stmt = conn.prepare_cached(
                "SELECT id FROM cursors ORDER BY active DESC, file_key, archived_ord, id",
            )?;
            stmt.query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?
        }
    };
    let direct_rank = ids.len();
    position(direct_rank, 0)?;
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE IF NOT EXISTS usage_scope (id INTEGER PRIMARY KEY, rank INTEGER NOT NULL);
         DELETE FROM temp.usage_scope;
         CREATE TEMP TABLE IF NOT EXISTS usage_dedup (pos INTEGER PRIMARY KEY, {EVENT_COLUMNS});
         DELETE FROM temp.usage_dedup;
         CREATE TEMP TABLE IF NOT EXISTS usage_kept (id INTEGER PRIMARY KEY);"
    ))?;
    {
        let mut stmt = conn
            .prepare_cached("INSERT OR IGNORE INTO temp.usage_scope (id, rank) VALUES (?1, ?2)")?;
        for (rank, id) in ids.iter().enumerate() {
            stmt.execute(params![id, rank as i64])?;
        }
    }

    // Direct keyed events join their stored group (they come last in the raw order).
    let mut direct_keyed: HashMap<(UsageProvider, String), Vec<usize>> = HashMap::new();
    for (idx, ev) in direct.iter().enumerate() {
        if let Some(key) = ev.dedup_key.as_deref() {
            let provider = match grouping {
                Grouping::ProviderAndKey => ev.provider,
                Grouping::KeyOnly => UsageProvider::Other,
            };
            direct_keyed
                .entry((provider, key.to_owned()))
                .or_default()
                .push(idx);
        }
    }

    // Pass 1: every dedup group, merged at its first position.
    {
        let kept_filter = if skip_kept {
            " AND NOT EXISTS (SELECT 1 FROM events k JOIN temp.usage_kept u ON u.id = k.cursor_id \
               WHERE k.dedup_key = e.dedup_key)"
        } else {
            ""
        };
        let cols: String = EVENT_COLUMNS
            .split(',')
            .map(|c| format!("e.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = conn.prepare(&format!(
            "SELECT s.rank, e.seq, {cols} FROM events e JOIN temp.usage_scope s ON s.id = e.cursor_id \
             WHERE e.dedup_key IS NOT NULL{kept_filter} ORDER BY e.dedup_key, e.provider"
        ))?;
        let mut rows = stmt.query([])?;
        let mut group: Vec<(i64, UsageEvent)> = Vec::new();
        let mut group_id: Option<(UsageProvider, String)> = None;
        let mut seen_rows: u32 = 0;
        while let Some(row) = rows.next()? {
            seen_rows = seen_rows.wrapping_add(1);
            if (seen_rows & 255) == 0 && is_cancelled(cancel) {
                return Err(cancelled_sql_error());
            }
            let rank: i64 = row.get(0)?;
            let seq: i64 = row.get(1)?;
            let ev = read_event(row, 2)?;
            let provider = match grouping {
                Grouping::ProviderAndKey => ev.provider,
                Grouping::KeyOnly => UsageProvider::Other,
            };
            let key = ev.dedup_key.clone().unwrap_or_default();
            let same = group_id
                .as_ref()
                .is_some_and(|(p, k)| *p == provider && *k == key);
            if !same {
                if let Some((p, k)) = group_id.take()
                    && let Some(idxs) = direct_keyed.remove(&(p, k))
                {
                    for idx in idxs {
                        group.push((position(direct_rank, idx as i64)?, direct[idx].clone()));
                    }
                }
                flush_group(conn, &mut group)?;
                group_id = Some((provider, key));
            }
            group.push((
                position(usize::try_from(rank).unwrap_or(usize::MAX), seq)?,
                ev,
            ));
        }
        if let Some((p, k)) = group_id.take()
            && let Some(idxs) = direct_keyed.remove(&(p, k))
        {
            for idx in idxs {
                group.push((position(direct_rank, idx as i64)?, direct[idx].clone()));
            }
        }
        flush_group(conn, &mut group)?;
        // Direct-only groups.
        let mut rest: Vec<Vec<usize>> = direct_keyed.into_values().collect();
        rest.sort_by_key(|idxs| idxs[0]);
        for idxs in rest {
            for idx in idxs {
                group.push((position(direct_rank, idx as i64)?, direct[idx].clone()));
            }
            flush_group(conn, &mut group)?;
        }
    }

    // Pass 2: merged groups and unkeyed rows, in position order.
    let mut merged_stmt = conn.prepare(&format!(
        "SELECT pos, {EVENT_COLUMNS} FROM temp.usage_dedup ORDER BY pos"
    ))?;
    let mut merged_rows = merged_stmt.query([])?;
    let mut pending: Option<(i64, UsageEvent)> = match merged_rows.next()? {
        Some(row) => Some((row.get(0)?, read_event(row, 1)?)),
        None => None,
    };
    let mut emitted_merged: u32 = 0;
    let mut emit_before = |limit: i64,
                           pending: &mut Option<(i64, UsageEvent)>,
                           f: &mut dyn FnMut(&UsageEvent)|
     -> rusqlite::Result<()> {
        while let Some((pos, ev)) = pending.as_ref() {
            if *pos >= limit {
                break;
            }
            emitted_merged = emitted_merged.wrapping_add(1);
            if (emitted_merged & 255) == 0 && is_cancelled(cancel) {
                return Err(cancelled_sql_error());
            }
            f(ev);
            *pending = match merged_rows.next()? {
                Some(row) => Some((row.get(0)?, read_event(row, 1)?)),
                None => None,
            };
        }
        Ok(())
    };
    let mut unkeyed = conn.prepare_cached(&format!(
        "SELECT seq, {EVENT_COLUMNS} FROM events WHERE cursor_id = ?1 AND dedup_key IS NULL ORDER BY seq"
    ))?;
    let mut unkeyed_rows: u32 = 0;
    for (rank, id) in ids.iter().enumerate() {
        if is_cancelled(cancel) {
            return Err(cancelled_sql_error());
        }
        let mut rows = unkeyed.query([id])?;
        while let Some(row) = rows.next()? {
            unkeyed_rows = unkeyed_rows.wrapping_add(1);
            if (unkeyed_rows & 255) == 0 && is_cancelled(cancel) {
                return Err(cancelled_sql_error());
            }
            let pos = position(rank, row.get(0)?)?;
            let ev = read_event(row, 1)?;
            emit_before(pos, &mut pending, f)?;
            f(&ev);
        }
    }
    for (idx, ev) in direct.iter().enumerate() {
        if ev.dedup_key.is_none() {
            emit_before(position(direct_rank, idx as i64)?, &mut pending, f)?;
            f(ev);
        }
    }
    emit_before(i64::MAX, &mut pending, f)?;
    drop(merged_rows);
    drop(merged_stmt);
    conn.execute_batch("DELETE FROM temp.usage_dedup; DELETE FROM temp.usage_scope;")?;
    Ok(())
}
