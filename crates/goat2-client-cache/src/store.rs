//! The cache's SQL: schema, the four write kinds, and the reads. Every function runs inside a transaction its
//! caller opened; none of them calls back into caller code.

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::CacheError;
use crate::kv_store;
use crate::model::{
    CacheWrite, ConsistencyViolation, Delta, MAX_THREAD_BASELINE_ORDINARY_SCOPES,
    MAX_THREAD_BASELINE_TOTAL_BYTES, ScopeRetentionEntry, ScopeSnapshot, ThreadScopeClass,
    classify_thread_baseline_scope, plan_thread_baseline_evictions,
};
use crate::shell_store;

pub(crate) const SCHEMA_VERSION: i64 = 4;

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

/// Creates or migrates the schema on a fresh (v0), v1, v2, or v3 file. An existing file at the
/// current version is only read, so a reopen while another process holds the write lock does not
/// need a write transaction.
pub(crate) fn ensure_schema(conn: &Connection) -> Result<(), CacheError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        SCHEMA_VERSION => Ok(()),
        0..=3 => {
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
                2 => {
                    shell_store::migrate_v2_to_v3(&tx)?;
                    shell_store::migrate_v3_to_v4(&tx)?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                }
                3 => {
                    shell_store::migrate_v3_to_v4(&tx)?;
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
            replace_baseline(conn, scope, *seq, payload, generation)?;
        }
        CacheWrite::ReplaceThreadPage {
            scope,
            expected,
            seq,
            payload,
        } => {
            let stored: Option<(u64, Vec<u8>)> = conn
                .prepare_cached("SELECT baseline_seq, baseline FROM scopes WHERE scope = ?1")?
                .query_row(params![scope], |row| {
                    Ok((from_sql(row.get(0)?), row.get(1)?))
                })
                .optional()?;
            if stored != *expected {
                let seq_of = |page: &Option<(u64, Vec<u8>)>| page.as_ref().map_or(0, |page| page.0);
                return Err(CacheError::CursorMismatch {
                    scope: scope.clone(),
                    expected: seq_of(expected),
                    actual: seq_of(&stored),
                });
            }
            replace_baseline(conn, scope, *seq, payload, generation)?;
        }
        CacheWrite::TouchThread { scope } => {
            mark_most_recent(conn, scope)?;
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
                if classify_thread_baseline_scope(scope).is_some() {
                    let max_rowid: i64 = conn
                        .prepare_cached("SELECT COALESCE(MAX(rowid), 0) FROM scopes")?
                        .query_row([], |row| row.get(0))?;
                    if max_rowid < i64::MAX {
                        conn.prepare_cached(
                            "UPDATE scopes SET rowid = ?4, cursor_seq = ?2, generation = ?3 WHERE scope = ?1",
                        )?
                        .execute(params![scope, to_sql(prev), to_sql(generation), max_rowid + 1])?;
                    } else {
                        conn.prepare_cached(
                            "UPDATE scopes SET cursor_seq = ?2, generation = ?3 WHERE scope = ?1",
                        )?
                        .execute(params![
                            scope,
                            to_sql(prev),
                            to_sql(generation)
                        ])?;
                    }
                    enforce_thread_baseline_retention(conn, scope)?;
                } else {
                    conn.prepare_cached(
                        "UPDATE scopes SET cursor_seq = ?2, generation = ?3 WHERE scope = ?1",
                    )?
                    .execute(params![
                        scope,
                        to_sql(prev),
                        to_sql(generation)
                    ])?;
                }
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
        CacheWrite::TrimShellCards {
            keep,
            clear_kv_prefix,
        } => shell_store::trim_shell_cards(conn, *keep, clear_kv_prefix, between_ops)?,
        CacheWrite::Batch(items) => {
            for item in items {
                apply(conn, item, generation, between_ops)?;
            }
        }
    }
    Ok(())
}

fn replace_baseline(
    conn: &Connection,
    scope: &str,
    seq: u64,
    payload: &[u8],
    generation: u64,
) -> Result<(), CacheError> {
    let existing: Option<(i64, Vec<u8>, i64, i64)> = conn
        .prepare_cached(
            "SELECT baseline_seq, baseline, cursor_seq, generation FROM scopes WHERE scope = ?1",
        )?
        .query_row(params![scope], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let has_deltas = conn
        .prepare_cached("SELECT 1 FROM deltas WHERE scope = ?1 LIMIT 1")?
        .query_row(params![scope], |row| row.get::<_, i64>(0))
        .optional()?
        .is_some();
    let thread_class = classify_thread_baseline_scope(scope);
    let unchanged = existing.as_ref().is_some_and(
        |(baseline_seq, existing_payload, cursor_seq, existing_gen)| {
            !has_deltas
                && *baseline_seq == to_sql(seq)
                && *cursor_seq == to_sql(seq)
                && *existing_gen == to_sql(generation)
                && existing_payload == payload
        },
    );

    if unchanged {
        if thread_class.is_some() {
            let removed_legacy = delete_legacy_thread_scope_if_present(conn, scope)?;
            let moved = mark_most_recent(conn, scope)?;
            if removed_legacy || moved {
                enforce_thread_baseline_retention(conn, scope)?;
            }
        }
    } else {
        if has_deltas {
            conn.prepare_cached("DELETE FROM deltas WHERE scope = ?1")?
                .execute(params![scope])?;
        }
        if thread_class.is_some() {
            let _ = delete_legacy_thread_scope_if_present(conn, scope)?;
            conn.prepare_cached(
                "INSERT OR REPLACE INTO scopes (scope, baseline_seq, baseline, cursor_seq, generation)
                 VALUES (?1, ?2, ?3, ?2, ?4)",
            )?
            .execute(params![scope, to_sql(seq), payload, to_sql(generation)])?;
            enforce_thread_baseline_retention(conn, scope)?;
        } else {
            conn.prepare_cached(
                "INSERT INTO scopes (scope, baseline_seq, baseline, cursor_seq, generation) VALUES (?1, ?2, ?3, ?2, ?4)
                 ON CONFLICT(scope) DO UPDATE SET baseline_seq = excluded.baseline_seq, baseline = excluded.baseline,
                 cursor_seq = excluded.cursor_seq, generation = excluded.generation",
            )?
            .execute(params![scope, to_sql(seq), payload, to_sql(generation)])?;
        }
    }
    Ok(())
}

/// Moves a scope to the newest end of the eviction order (`rowid`). False when it was there already or is not stored.
fn mark_most_recent(conn: &Connection, scope: &str) -> Result<bool, CacheError> {
    let moved = conn
        .prepare_cached(
            "UPDATE scopes SET rowid = (SELECT MAX(rowid) FROM scopes) + 1
             WHERE scope = ?1 AND rowid < (SELECT MAX(rowid) FROM scopes)
               AND (SELECT MAX(rowid) FROM scopes) < ?2",
        )?
        .execute(params![scope, i64::MAX])?;
    Ok(moved > 0)
}

/// Whether reading this scope should refresh its place in the eviction order: a thread that is not the newest already.
pub(crate) fn is_behind_in_eviction_order(
    conn: &Connection,
    scope: &str,
) -> Result<bool, CacheError> {
    if classify_thread_baseline_scope(scope).is_none() {
        return Ok(false);
    }
    let behind: Option<bool> = conn
        .prepare_cached(
            "SELECT rowid < (SELECT MAX(rowid) FROM scopes) FROM scopes WHERE scope = ?1",
        )?
        .query_row(params![scope], |row| row.get(0))
        .optional()?;
    Ok(behind == Some(true))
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

fn delete_legacy_thread_scope_if_present(
    conn: &Connection,
    canonical_scope: &str,
) -> Result<bool, CacheError> {
    if canonical_scope.starts_with('[') {
        return Ok(false);
    }
    let Some((env, thread)) = canonical_scope.split_once(':') else {
        return Ok(false);
    };
    let Ok(legacy) = serde_json::to_string(&[env, thread]) else {
        return Ok(false);
    };
    let exists: Option<i64> = conn
        .prepare_cached("SELECT 1 FROM scopes WHERE scope = ?1")?
        .query_row(params![&legacy], |row| row.get(0))
        .optional()?;
    if exists.is_none() {
        return Ok(false);
    }
    conn.prepare_cached("DELETE FROM deltas WHERE scope = ?1")?
        .execute(params![&legacy])?;
    conn.prepare_cached("DELETE FROM scopes WHERE scope = ?1")?
        .execute(params![&legacy])?;
    Ok(true)
}

fn enforce_thread_baseline_retention(
    conn: &Connection,
    protected_scope: &str,
) -> Result<(), CacheError> {
    let mut stmt = conn.prepare_cached(
        "SELECT s.scope,
                LENGTH(s.baseline) + COALESCE((SELECT SUM(LENGTH(d.payload)) FROM deltas d WHERE d.scope = s.scope), 0)
         FROM scopes s
         ORDER BY s.rowid ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut entries = Vec::new();
    for row in rows {
        let (scope, byte_len) = row?;
        let Some(class) = classify_thread_baseline_scope(&scope) else {
            continue;
        };
        entries.push(ScopeRetentionEntry {
            scope,
            bytes: usize::try_from(byte_len.max(0)).unwrap_or(usize::MAX),
            bot: class == ThreadScopeClass::Bot,
        });
    }
    let evicted = plan_thread_baseline_evictions(
        &entries,
        protected_scope,
        MAX_THREAD_BASELINE_ORDINARY_SCOPES,
        MAX_THREAD_BASELINE_TOTAL_BYTES,
    );
    for scope in evicted {
        conn.prepare_cached("DELETE FROM deltas WHERE scope = ?1")?
            .execute(params![&scope])?;
        conn.prepare_cached("DELETE FROM scopes WHERE scope = ?1")?
            .execute(params![&scope])?;
    }
    Ok(())
}

/// Seqs and generations are validated to fit i64 before any write (`CacheWrite::validate`).
fn to_sql(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn from_sql(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    use crate::{CacheConfig, ClientCache, ReadClass, WriteClass};

    fn open_temp_cache() -> (tempfile::TempDir, ClientCache) {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = ClientCache::open(dir.path().join("conv.sqlite"), 1, CacheConfig::default())
            .expect("open cache");
        (dir, cache)
    }

    #[test]
    fn ordinary_threads_leave_oldest_first_above_the_row_limit_while_bots_stay() {
        let (_dir, cache) = open_temp_cache();
        // Pin two bot conversations first (oldest).
        for bot in [
            "env-1:channel-bot:main",
            "[\"env-1\",\"goat-bot-session:s1\"]",
        ] {
            cache
                .write(
                    1,
                    WriteClass::Essential,
                    CacheWrite::ReplaceBaseline {
                        scope: bot.into(),
                        seq: 1,
                        payload: b"bot".to_vec(),
                    },
                )
                .expect("write bot");
        }
        // Write one ordinary thread too many (mix of canonical and legacy RN JSON keys).
        let limit = MAX_THREAD_BASELINE_ORDINARY_SCOPES;
        for i in 0..=limit as u64 {
            let scope = if i % 2 == 0 {
                format!("env-1:thr-{i:02}")
            } else {
                serde_json::to_string(&["env-1", &format!("thr-{i:02}")]).expect("json")
            };
            cache
                .write(
                    1,
                    WriteClass::Essential,
                    CacheWrite::ReplaceBaseline {
                        scope,
                        seq: i + 1,
                        payload: format!("payload-{i}").into_bytes(),
                    },
                )
                .expect("write ordinary");
        }
        let scopes = cache
            .list_scopes(1, ReadClass::Required)
            .expect("list")
            .value;
        // Every ordinary thread but the oldest (thr-00), and both bots.
        assert_eq!(scopes.len(), limit + 2, "scopes: {scopes:?}");
        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:thr-00")
                .expect("load")
                .value
                .is_none(),
            "oldest ordinary thread must be evicted"
        );
        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:channel-bot:main")
                .expect("load")
                .value
                .is_some(),
            "bot thread must stay pinned against ordinary count limit"
        );
        assert!(
            cache
                .load_scope(
                    1,
                    ReadClass::Required,
                    "[\"env-1\",\"goat-bot-session:s1\"]"
                )
                .expect("load")
                .value
                .is_some(),
            "legacy RN bot thread must stay pinned against ordinary count limit"
        );
        assert!(cache.verify_consistency(1).expect("verify").is_empty());
    }

    #[test]
    fn total_byte_budget_evicts_ordinary_first_then_oldest_bots_and_protects_current_scope() {
        let (_dir, cache) = open_temp_cache();
        // An old bot, an ordinary thread and a new bot, a little under a third of the budget each: they fit.
        let third = MAX_THREAD_BASELINE_TOTAL_BYTES / 3 - 1024;
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:channel-bot:old".into(),
                    seq: 1,
                    payload: vec![1u8; third],
                },
            )
            .expect("bot old");
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:thr-ordinary".into(),
                    seq: 1,
                    payload: vec![2u8; third],
                },
            )
            .expect("ordinary");
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::AppendDeltas {
                    scope: "env-1:thr-ordinary".into(),
                    expected_cursor: 1,
                    deltas: vec![Delta {
                        seq: 2,
                        payload: b"delta-to-clean-up".to_vec(),
                    }],
                },
            )
            .expect("ordinary delta");
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:channel-bot:new".into(),
                    seq: 1,
                    payload: vec![3u8; third],
                },
            )
            .expect("bot new");

        // Half of the budget more is too much. The ordinary thread goes first, which is not enough, then the oldest bot.
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:channel-member-bot:latest".into(),
                    seq: 1,
                    payload: vec![4u8; third * 3 / 2],
                },
            )
            .expect("member bot");

        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:thr-ordinary")
                .expect("load")
                .value
                .is_none(),
            "ordinary thread must be evicted first when over the byte budget"
        );
        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:channel-bot:old")
                .expect("load")
                .value
                .is_none(),
            "oldest bot must be evicted once ordinary threads cannot free enough space"
        );
        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:channel-bot:new")
                .expect("load")
                .value
                .is_some()
        );
        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:channel-member-bot:latest")
                .expect("load")
                .value
                .is_some()
        );
        // A baseline as large as the whole budget never evicts itself (the older bots go instead).
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:channel-bot:huge".into(),
                    seq: 1,
                    payload: vec![5u8; MAX_THREAD_BASELINE_TOTAL_BYTES],
                },
            )
            .expect("huge bot");
        let scopes = cache
            .list_scopes(1, ReadClass::Required)
            .expect("list")
            .value;
        assert_eq!(scopes, vec!["env-1:channel-bot:huge".to_owned()]);
        // Zero orphaned deltas after evicting scopes that had deltas.
        assert!(cache.verify_consistency(1).expect("verify").is_empty());
    }

    #[test]
    fn touching_older_scope_refreshes_lru_and_roster_scopes_stay_outside_eviction() {
        let (_dir, cache) = open_temp_cache();
        let roster = format!(r#"["bot-roster",1,"env-1","{}"]"#, "a".repeat(64));
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: roster.clone(),
                    seq: 1,
                    payload: b"roster".to_vec(),
                },
            )
            .expect("roster");
        for i in 0..MAX_THREAD_BASELINE_ORDINARY_SCOPES as u64 {
            cache
                .write(
                    1,
                    WriteClass::Essential,
                    CacheWrite::ReplaceBaseline {
                        scope: format!("env-1:thr-{i:02}"),
                        seq: 1,
                        payload: b"same".to_vec(),
                    },
                )
                .expect("write");
        }
        // Touch thr-00 with an identical baseline -> becomes MRU, so thr-01 is now LRU!
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:thr-00".into(),
                    seq: 1,
                    payload: b"same".to_vec(),
                },
            )
            .expect("touch thr-00");
        // Insert one ordinary thread too many -> must evict thr-01 (not thr-00, and not roster).
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::ReplaceBaseline {
                    scope: "env-1:thr-new".into(),
                    seq: 1,
                    payload: b"new".to_vec(),
                },
            )
            .expect("write thr-new");

        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:thr-00")
                .expect("load")
                .value
                .is_some(),
            "recently touched thr-00 must survive"
        );
        assert!(
            cache
                .load_scope(1, ReadClass::Required, "env-1:thr-01")
                .expect("load")
                .value
                .is_none(),
            "oldest untouched thr-01 must be evicted"
        );
        assert!(
            cache
                .load_scope(1, ReadClass::Required, &roster)
                .expect("load")
                .value
                .is_some(),
            "roster scope must remain outside thread baseline LRU"
        );
        assert!(cache.verify_consistency(1).expect("verify").is_empty());
    }
}
