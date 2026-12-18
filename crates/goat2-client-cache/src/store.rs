//! The cache's SQL: schema, the four write kinds, and the reads. Every function runs inside a transaction its
//! caller opened; none of them calls back into caller code.

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::CacheError;
use crate::kv_store;
use crate::model::{CacheWrite, ConsistencyViolation, Delta, ScopeSnapshot};
use crate::shell_store;

pub(crate) const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS scopes (
    scope TEXT PRIMARY KEY NOT NULL,
    baseline_seq INTEGER NOT NULL,
    baseline BLOB NOT NULL,
    cursor_seq INTEGER NOT NULL,
    generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS deltas (
    scope TEXT NOT NULL,
    seq INTEGER NOT NULL,
    payload BLOB NOT NULL,
    generation INTEGER NOT NULL,
    PRIMARY KEY (scope, seq)
) WITHOUT ROWID;
";

/// Creates or migrates the schema on a fresh (v0) or v1 file. An existing file at the current version is only
/// read, so a reopen while another process holds the write lock does not need a write transaction.
pub(crate) fn ensure_schema(conn: &Connection) -> Result<(), CacheError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        SCHEMA_VERSION => Ok(()),
        0 | 1 => {
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            match version {
                0 => {
                    tx.execute_batch(SCHEMA)?;
                    tx.execute_batch(kv_store::KV_SCHEMA)?;
                    tx.execute_batch(shell_store::SHELL_SCHEMA)?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                }
                1 => {
                    tx.execute_batch(kv_store::KV_SCHEMA)?;
                    tx.execute_batch(shell_store::SHELL_SCHEMA)?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                }
                SCHEMA_VERSION => {}
                other => return Err(CacheError::UnsupportedSchema(other)),
            }
            tx.commit()?;
            Ok(())
        }
        other => Err(CacheError::UnsupportedSchema(other)),
    }
}

/// Applies one write inside the caller's transaction. `between_ops` runs before every op of a batch and
/// aborts the write (the caller rolls back) when it returns an error.
pub(crate) fn apply(
    conn: &Connection,
    op: &CacheWrite,
    generation: u64,
    between_ops: &mut dyn FnMut() -> Result<(), CacheError>,
) -> Result<(), CacheError> {
    between_ops()?;
    match op {
        CacheWrite::ReplaceBaseline {
            scope,
            seq,
            payload,
        } => {
            conn.prepare_cached("DELETE FROM deltas WHERE scope = ?1")?
                .execute(params![scope])?;
            conn.prepare_cached(
                "INSERT INTO scopes (scope, baseline_seq, baseline, cursor_seq, generation) VALUES (?1, ?2, ?3, ?2, ?4)
                 ON CONFLICT(scope) DO UPDATE SET baseline_seq = excluded.baseline_seq, baseline = excluded.baseline,
                 cursor_seq = excluded.cursor_seq, generation = excluded.generation",
            )?
            .execute(params![scope, to_sql(*seq), payload, to_sql(generation)])?;
        }
        CacheWrite::AppendDeltas {
            scope,
            expected_cursor,
            deltas,
        } => {
            let stored: Option<i64> = conn
                .prepare_cached("SELECT cursor_seq FROM scopes WHERE scope = ?1")?
                .query_row(params![scope], |row| row.get(0))
                .optional()?;
            let Some(stored) = stored else {
                return Err(CacheError::UnknownScope {
                    scope: scope.clone(),
                });
            };
            let actual = from_sql(stored);
            if actual != *expected_cursor {
                return Err(CacheError::CursorMismatch {
                    scope: scope.clone(),
                    expected: *expected_cursor,
                    actual,
                });
            }
            let mut prev = actual;
            for Delta { seq, payload } in deltas {
                if prev.checked_add(1) != Some(*seq) {
                    return Err(CacheError::SeqGap {
                        scope: scope.clone(),
                        expected_prev: prev,
                        got: *seq,
                    });
                }
                conn.prepare_cached(
                    "INSERT INTO deltas (scope, seq, payload, generation) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![
                    scope,
                    to_sql(*seq),
                    payload,
                    to_sql(generation)
                ])?;
                prev = *seq;
            }
            if !deltas.is_empty() {
                conn.prepare_cached(
                    "UPDATE scopes SET cursor_seq = ?2, generation = ?3 WHERE scope = ?1",
                )?
                .execute(params![scope, to_sql(prev), to_sql(generation)])?;
            }
        }
        CacheWrite::RemoveScope { scope } => {
            conn.prepare_cached("DELETE FROM deltas WHERE scope = ?1")?
                .execute(params![scope])?;
            conn.prepare_cached("DELETE FROM scopes WHERE scope = ?1")?
                .execute(params![scope])?;
        }
        CacheWrite::PutKv {
            key,
            value,
            version,
            updated_at_ms,
            expires_at_ms,
        } => kv_store::put_kv(conn, key, value, *version, *updated_at_ms, *expires_at_ms)?,
        CacheWrite::DeleteKv { key } => kv_store::delete_kv(conn, key)?,
        CacheWrite::PruneExpiredKv { now_ms } => kv_store::prune_expired_kv(conn, *now_ms)?,
        CacheWrite::ClearKvPrefix { prefix } => kv_store::clear_kv_prefix(conn, prefix)?,
        CacheWrite::ClearAllKv => kv_store::clear_all_kv(conn)?,
        CacheWrite::UpsertShellCards { cards } => {
            shell_store::upsert_shell_cards(conn, cards, generation, between_ops)?
        }
        CacheWrite::DeleteShellCards { keys } => {
            shell_store::delete_shell_cards(conn, keys, between_ops)?
        }
        CacheWrite::ClearShellMachine { machine_id } => {
            shell_store::clear_shell_machine(conn, machine_id)?
        }
        CacheWrite::ClearAllShellCards => shell_store::clear_all_shell_cards(conn)?,
        CacheWrite::Batch(items) => {
            for item in items {
                apply(conn, item, generation, between_ops)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn load_scope(
    conn: &Connection,
    scope: &str,
) -> Result<Option<ScopeSnapshot>, CacheError> {
    let head = conn
        .prepare_cached(
            "SELECT baseline_seq, baseline, cursor_seq, generation FROM scopes WHERE scope = ?1",
        )?
        .query_row(params![scope], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .optional()?;
    let Some((baseline_seq, baseline, cursor_seq, generation)) = head else {
        return Ok(None);
    };
    let mut stmt =
        conn.prepare_cached("SELECT seq, payload FROM deltas WHERE scope = ?1 ORDER BY seq")?;
    let deltas = stmt
        .query_map(params![scope], |row| {
            Ok(Delta {
                seq: from_sql(row.get(0)?),
                payload: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(ScopeSnapshot {
        scope: scope.to_owned(),
        baseline_seq: from_sql(baseline_seq),
        baseline,
        deltas,
        cursor_seq: from_sql(cursor_seq),
        generation: from_sql(generation),
    }))
}

pub(crate) fn list_scopes(conn: &Connection) -> Result<Vec<String>, CacheError> {
    let mut stmt = conn.prepare_cached("SELECT scope FROM scopes ORDER BY scope")?;
    let scopes = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(scopes)
}

/// Checks that every scope's cursor is its baseline plus a contiguous run of deltas and that no delta lacks a
/// scope. With (scope, seq) unique, count == cursor - baseline, min == baseline + 1 and max == cursor prove
/// the run is contiguous.
pub(crate) fn verify(conn: &Connection) -> Result<Vec<ConsistencyViolation>, CacheError> {
    let mut out = Vec::new();
    let mut stmt = conn.prepare_cached(
        "SELECT s.scope, s.baseline_seq, s.cursor_seq, COUNT(d.seq), MIN(d.seq), MAX(d.seq)
         FROM scopes s LEFT JOIN deltas d ON d.scope = s.scope GROUP BY s.scope ORDER BY s.scope",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<i64>>(4)?,
            row.get::<_, Option<i64>>(5)?,
        ))
    })?;
    for row in rows {
        let (scope, baseline, cursor, count, min, max) = row?;
        let first = baseline.checked_add(1);
        let detail = if cursor < baseline {
            Some(format!("cursor {cursor} behind baseline {baseline}"))
        } else if Some(count) != cursor.checked_sub(baseline) {
            Some(format!(
                "cursor {cursor} != baseline {baseline} + {count} deltas"
            ))
        } else if count > 0 && (first.is_none() || min != first || max != Some(cursor)) {
            Some(format!(
                "deltas {min:?}..={max:?} do not run from baseline {baseline} + 1 to {cursor}"
            ))
        } else {
            None
        };
        if let Some(detail) = detail {
            out.push(ConsistencyViolation { scope, detail });
        }
    }
    let mut orphans = conn.prepare_cached(
        "SELECT DISTINCT scope FROM deltas WHERE scope NOT IN (SELECT scope FROM scopes)",
    )?;
    for scope in orphans.query_map([], |row| row.get::<_, String>(0))? {
        out.push(ConsistencyViolation {
            scope: scope?,
            detail: "deltas without a scope row".into(),
        });
    }
    shell_store::verify_shell_counts(conn, &mut out)?;
    Ok(out)
}

/// Seqs and generations are validated to fit i64 before any write (`CacheWrite::validate`).
fn to_sql(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn from_sql(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
