//! Dedicated lazy SQLite store (`<dataDir>/routine-threads.sqlite`) for single-thread routine
//! isolation checkpoints and versioned, editable lasting rules. Independent of Proactive Bot so
//! routines remain isolated even when Proactive Bot is disabled.

use std::path::{Path, PathBuf};

use goat2_host_kit::primitives::sha256_hex;
use goat2_host_kit::sqlite_journal::Journal;
use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

pub(crate) const FILE: &str = "routine-threads.sqlite";
const SCHEMA_VERSION: i32 = 1;
pub const MAX_LASTING_RULES_PER_THREAD: usize = 64;

/// Persisted state for one thread enrolled in single-thread routine isolation mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineThreadRecord {
    pub thread_id: String,
    pub task_id: String,
    pub enabled: bool,
    pub rule_revision: u64,
    pub active_session_rule_revision: u64,
    pub last_run_id: Option<String>,
    pub last_run_seq: Option<u64>,
    pub last_run_outcome: Option<String>,
    pub last_run_summary: Option<String>,
    pub last_substantive_summary: Option<String>,
    pub updated_at_ms: i64,
}

/// One editable, versioned lasting rule promoted from a verified owner instruction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineLastingRule {
    pub rule_id: String,
    pub thread_id: String,
    pub title: String,
    pub body: String,
    pub version: u32,
    pub active: bool,
    pub source_input_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Audit revision entry for a lasting rule mutation (`promoted`, `edited`, `removed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRuleRevision {
    pub rule_id: String,
    pub thread_id: String,
    pub version: u32,
    pub action: String,
    pub prev_body: Option<String>,
    pub new_body: Option<String>,
    pub source_input_id: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct RoutineThreadStore {
    path: PathBuf,
}

impl RoutineThreadStore {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let store = Self {
            path: data_dir.join(FILE),
        };
        let conn = store.connect()?;
        Self::init_schema(&conn)?;
        Ok(store)
    }

    pub fn exists_in(data_dir: &Path) -> bool {
        data_dir.join(FILE).exists()
    }

    fn connect(&self) -> Result<Connection, String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create routine-threads dir failed: {e}"))?;
        }
        let conn = Connection::open(&self.path)
            .map_err(|e| format!("open routine-threads.sqlite failed: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("set busy_timeout failed: {e}"))?;
        let journal = Journal::prepare(&conn, "routine_threads")
            .map_err(|e| format!("prepare routine_threads journal failed: {e}"))?;
        sqlite_space::prefer_incremental(&conn)
            .map_err(|e| format!("set auto_vacuum failed: {e}"))?;
        journal
            .apply(&conn, "FULL")
            .map_err(|e| format!("apply journal failed: {e}"))?;
        conn.pragma_update(
            None,
            "journal_size_limit",
            sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
        )
        .map_err(|e| format!("set journal_size_limit failed: {e}"))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| format!("set foreign_keys failed: {e}"))?;
        Ok(conn)
    }

    fn init_schema(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS routine_thread_isolation (
                thread_id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                rule_revision INTEGER NOT NULL DEFAULT 0,
                active_session_rule_revision INTEGER NOT NULL DEFAULT 0,
                last_run_id TEXT,
                last_run_seq INTEGER,
                last_run_outcome TEXT,
                last_run_summary TEXT,
                last_substantive_summary TEXT,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS routine_lasting_rules (
                rule_id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                normalized_hash TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                active INTEGER NOT NULL DEFAULT 1,
                source_input_id TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_routine_rules_source
                ON routine_lasting_rules(thread_id, source_input_id)
                WHERE source_input_id IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_routine_rules_active_hash
                ON routine_lasting_rules(thread_id, normalized_hash)
                WHERE active = 1;
            CREATE TABLE IF NOT EXISTS routine_rule_revisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                rule_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                version INTEGER NOT NULL,
                action TEXT NOT NULL,
                prev_body TEXT,
                new_body TEXT,
                source_input_id TEXT,
                created_at_ms INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("init routine-threads schema failed: {e}"))?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|e| format!("set routine-threads user_version failed: {e}"))?;
        Ok(())
    }

    pub fn set_mode(
        &self,
        thread_id: &str,
        task_id: &str,
        enabled: bool,
        now_ms: i64,
    ) -> Result<RoutineThreadRecord, String> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO routine_thread_isolation
                (thread_id, task_id, enabled, rule_revision, active_session_rule_revision, updated_at_ms)
             VALUES (?1, ?2, ?3, 0, 0, ?4)
             ON CONFLICT(thread_id) DO UPDATE SET
                task_id = excluded.task_id,
                enabled = excluded.enabled,
                updated_at_ms = excluded.updated_at_ms",
            params![thread_id, task_id, i64::from(enabled), now_ms],
        )
        .map_err(|e| format!("set routine thread mode failed: {e}"))?;
        self.get_mode(thread_id)?
            .ok_or_else(|| "routine thread record missing after upsert".into())
    }

    pub fn get_mode(&self, thread_id: &str) -> Result<Option<RoutineThreadRecord>, String> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT thread_id, task_id, enabled, rule_revision, active_session_rule_revision,
                    last_run_id, last_run_seq, last_run_outcome, last_run_summary,
                    last_substantive_summary, updated_at_ms
             FROM routine_thread_isolation WHERE thread_id = ?1",
            params![thread_id],
            |r| {
                Ok(RoutineThreadRecord {
                    thread_id: r.get(0)?,
                    task_id: r.get(1)?,
                    enabled: r.get::<_, i64>(2)? != 0,
                    rule_revision: r.get::<_, i64>(3)?.max(0) as u64,
                    active_session_rule_revision: r.get::<_, i64>(4)?.max(0) as u64,
                    last_run_id: r.get(5)?,
                    last_run_seq: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                    last_run_outcome: r.get(7)?,
                    last_run_summary: r.get(8)?,
                    last_substantive_summary: r.get(9)?,
                    updated_at_ms: r.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("get routine thread mode failed: {e}"))
    }

    pub fn mark_session_rule_revision(&self, thread_id: &str, rev: u64) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE routine_thread_isolation
             SET active_session_rule_revision = ?2
             WHERE thread_id = ?1",
            params![thread_id, rev as i64],
        )
        .map_err(|e| format!("mark session rule revision failed: {e}"))?;
        Ok(())
    }
}

/// Parameters recorded for one completed routine run checkpoint.
#[derive(Debug, Clone, Copy)]
pub struct LastRunCheckpoint<'a> {
    pub run_id: &'a str,
    pub run_seq: Option<u64>,
    pub outcome: &'a str,
    pub summary: Option<&'a str>,
    pub preserve_substantive: bool,
    pub now_ms: i64,
}

impl RoutineThreadStore {
    pub fn record_last_run(
        &self,
        thread_id: &str,
        cp: &LastRunCheckpoint<'_>,
    ) -> Result<(), String> {
        let conn = self.connect()?;
        if cp.preserve_substantive {
            conn.execute(
                "UPDATE routine_thread_isolation
                 SET last_run_id = ?2, last_run_seq = ?3, last_run_outcome = ?4,
                     last_run_summary = ?5, updated_at_ms = ?6
                 WHERE thread_id = ?1",
                params![
                    thread_id,
                    cp.run_id,
                    cp.run_seq.map(|s| s as i64),
                    cp.outcome,
                    cp.summary,
                    cp.now_ms
                ],
            )
            .map_err(|e| format!("record silent routine last run failed: {e}"))?;
        } else {
            conn.execute(
                "UPDATE routine_thread_isolation
                 SET last_run_id = ?2, last_run_seq = ?3, last_run_outcome = ?4,
                     last_run_summary = ?5,
                     last_substantive_summary = COALESCE(?5, last_substantive_summary),
                     updated_at_ms = ?6
                 WHERE thread_id = ?1",
                params![
                    thread_id,
                    cp.run_id,
                    cp.run_seq.map(|s| s as i64),
                    cp.outcome,
                    cp.summary,
                    cp.now_ms
                ],
            )
            .map_err(|e| format!("record routine last run failed: {e}"))?;
        }
        Ok(())
    }

    pub fn promote_rule(
        &self,
        thread_id: &str,
        source_input_id: &str,
        title: &str,
        body: &str,
        now_ms: i64,
    ) -> Result<RoutineLastingRule, String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin promote rule tx failed: {e}"))?;

        let enrolled: Option<i64> = tx
            .query_row(
                "SELECT enabled FROM routine_thread_isolation WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("check routine thread enrollment failed: {e}"))?;
        if enrolled != Some(1) {
            return Err("thread is not enrolled in single-thread routine isolation mode".into());
        }

        // Idempotent retry for the same source_input_id returns the existing rule.
        if let Some(existing) = tx
            .query_row(
                "SELECT rule_id, thread_id, title, body, version, active, source_input_id,
                        created_at_ms, updated_at_ms
                 FROM routine_lasting_rules
                 WHERE thread_id = ?1 AND source_input_id = ?2",
                params![thread_id, source_input_id],
                row_to_rule,
            )
            .optional()
            .map_err(|e| format!("lookup promoted rule by source failed: {e}"))?
        {
            tx.commit()
                .map_err(|e| format!("commit idempotent promote failed: {e}"))?;
            return Ok(existing);
        }

        let active_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM routine_lasting_rules WHERE thread_id = ?1 AND active = 1",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("count active routine rules failed: {e}"))?;
        if active_count as usize >= MAX_LASTING_RULES_PER_THREAD {
            return Err(format!(
                "thread already has the maximum of {MAX_LASTING_RULES_PER_THREAD} active lasting rules"
            ));
        }

        let norm_hash = normalized_rule_hash(body);
        let dup: Option<String> = tx
            .query_row(
                "SELECT rule_id FROM routine_lasting_rules
                 WHERE thread_id = ?1 AND normalized_hash = ?2 AND active = 1",
                params![thread_id, norm_hash],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("check duplicate routine rule failed: {e}"))?;
        if dup.is_some() {
            return Err("an identical active lasting rule already exists for this routine".into());
        }

        let rule_id = format!("rrule_{}", uuid::Uuid::new_v4().simple());
        tx.execute(
            "INSERT INTO routine_lasting_rules
                (rule_id, thread_id, title, body, normalized_hash, version, active,
                 source_input_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, 1, ?6, ?7, ?7)",
            params![
                rule_id,
                thread_id,
                title,
                body,
                norm_hash,
                source_input_id,
                now_ms
            ],
        )
        .map_err(|e| format!("insert routine lasting rule failed: {e}"))?;
        tx.execute(
            "INSERT INTO routine_rule_revisions
                (rule_id, thread_id, version, action, prev_body, new_body, source_input_id, created_at_ms)
             VALUES (?1, ?2, 1, 'promoted', NULL, ?3, ?4, ?5)",
            params![rule_id, thread_id, body, source_input_id, now_ms],
        )
        .map_err(|e| format!("insert promote revision failed: {e}"))?;
        tx.execute(
            "UPDATE routine_thread_isolation
             SET rule_revision = rule_revision + 1, updated_at_ms = ?2
             WHERE thread_id = ?1",
            params![thread_id, now_ms],
        )
        .map_err(|e| format!("bump routine rule_revision failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit promote rule tx failed: {e}"))?;

        Ok(RoutineLastingRule {
            rule_id,
            thread_id: thread_id.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
            version: 1,
            active: true,
            source_input_id: Some(source_input_id.to_owned()),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        })
    }

    pub fn edit_rule(
        &self,
        thread_id: &str,
        rule_id: &str,
        expected_version: u32,
        new_title: &str,
        new_body: &str,
        now_ms: i64,
    ) -> Result<RoutineLastingRule, String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin edit rule tx failed: {e}"))?;
        let current = tx
            .query_row(
                "SELECT rule_id, thread_id, title, body, version, active, source_input_id,
                        created_at_ms, updated_at_ms
                 FROM routine_lasting_rules
                 WHERE thread_id = ?1 AND rule_id = ?2",
                params![thread_id, rule_id],
                row_to_rule,
            )
            .optional()
            .map_err(|e| format!("lookup rule for edit failed: {e}"))?
            .ok_or_else(|| format!("lasting rule '{rule_id}' not found"))?;
        if !current.active {
            return Err("cannot edit a removed lasting rule".into());
        }
        if current.version != expected_version {
            return Err(format!(
                "version conflict: expected {expected_version}, current {}",
                current.version
            ));
        }
        let norm_hash = normalized_rule_hash(new_body);
        let next_version = current.version.saturating_add(1);
        let changed = tx
            .execute(
                "UPDATE routine_lasting_rules
                 SET title = ?3, body = ?4, normalized_hash = ?5, version = ?6, updated_at_ms = ?7
                 WHERE thread_id = ?1 AND rule_id = ?2 AND version = ?8 AND active = 1",
                params![
                    thread_id,
                    rule_id,
                    new_title,
                    new_body,
                    norm_hash,
                    next_version,
                    now_ms,
                    expected_version
                ],
            )
            .map_err(|e| format!("update lasting rule failed: {e}"))?;
        if changed == 0 {
            return Err("lasting rule update lost optimistic concurrency check".into());
        }
        tx.execute(
            "INSERT INTO routine_rule_revisions
                (rule_id, thread_id, version, action, prev_body, new_body, source_input_id, created_at_ms)
             VALUES (?1, ?2, ?3, 'edited', ?4, ?5, NULL, ?6)",
            params![rule_id, thread_id, next_version, current.body, new_body, now_ms],
        )
        .map_err(|e| format!("insert edit revision failed: {e}"))?;
        tx.execute(
            "UPDATE routine_thread_isolation
             SET rule_revision = rule_revision + 1, updated_at_ms = ?2
             WHERE thread_id = ?1",
            params![thread_id, now_ms],
        )
        .map_err(|e| format!("bump rule_revision on edit failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit edit rule tx failed: {e}"))?;

        Ok(RoutineLastingRule {
            rule_id: current.rule_id,
            thread_id: current.thread_id,
            title: new_title.to_owned(),
            body: new_body.to_owned(),
            version: next_version,
            active: true,
            source_input_id: current.source_input_id,
            created_at_ms: current.created_at_ms,
            updated_at_ms: now_ms,
        })
    }

    pub fn remove_rule(
        &self,
        thread_id: &str,
        rule_id: &str,
        expected_version: u32,
        now_ms: i64,
    ) -> Result<(), String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin remove rule tx failed: {e}"))?;
        let current = tx
            .query_row(
                "SELECT rule_id, thread_id, title, body, version, active, source_input_id,
                        created_at_ms, updated_at_ms
                 FROM routine_lasting_rules
                 WHERE thread_id = ?1 AND rule_id = ?2",
                params![thread_id, rule_id],
                row_to_rule,
            )
            .optional()
            .map_err(|e| format!("lookup rule for remove failed: {e}"))?
            .ok_or_else(|| format!("lasting rule '{rule_id}' not found"))?;
        if !current.active {
            return Ok(());
        }
        if current.version != expected_version {
            return Err(format!(
                "version conflict: expected {expected_version}, current {}",
                current.version
            ));
        }
        let next_version = current.version.saturating_add(1);
        tx.execute(
            "UPDATE routine_lasting_rules
             SET active = 0, version = ?3, updated_at_ms = ?4
             WHERE thread_id = ?1 AND rule_id = ?2 AND version = ?5",
            params![thread_id, rule_id, next_version, now_ms, expected_version],
        )
        .map_err(|e| format!("soft-delete lasting rule failed: {e}"))?;
        tx.execute(
            "INSERT INTO routine_rule_revisions
                (rule_id, thread_id, version, action, prev_body, new_body, source_input_id, created_at_ms)
             VALUES (?1, ?2, ?3, 'removed', ?4, NULL, NULL, ?5)",
            params![rule_id, thread_id, next_version, current.body, now_ms],
        )
        .map_err(|e| format!("insert remove revision failed: {e}"))?;
        tx.execute(
            "UPDATE routine_thread_isolation
             SET rule_revision = rule_revision + 1, updated_at_ms = ?2
             WHERE thread_id = ?1",
            params![thread_id, now_ms],
        )
        .map_err(|e| format!("bump rule_revision on remove failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit remove rule tx failed: {e}"))?;
        Ok(())
    }

    pub fn list_active_rules(&self, thread_id: &str) -> Result<Vec<RoutineLastingRule>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT rule_id, thread_id, title, body, version, active, source_input_id,
                        created_at_ms, updated_at_ms
                 FROM routine_lasting_rules
                 WHERE thread_id = ?1 AND active = 1
                 ORDER BY created_at_ms ASC, rule_id ASC",
            )
            .map_err(|e| format!("prepare list active rules failed: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], row_to_rule)
            .map_err(|e| format!("query active rules failed: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("read active rule row failed: {e}"))?);
        }
        Ok(out)
    }

    pub fn list_revisions(
        &self,
        thread_id: &str,
        rule_id: &str,
    ) -> Result<Vec<RoutineRuleRevision>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT rule_id, thread_id, version, action, prev_body, new_body,
                        source_input_id, created_at_ms
                 FROM routine_rule_revisions
                 WHERE thread_id = ?1 AND rule_id = ?2
                 ORDER BY version ASC, id ASC",
            )
            .map_err(|e| format!("prepare list rule revisions failed: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id, rule_id], |r| {
                Ok(RoutineRuleRevision {
                    rule_id: r.get(0)?,
                    thread_id: r.get(1)?,
                    version: r.get(2)?,
                    action: r.get(3)?,
                    prev_body: r.get(4)?,
                    new_body: r.get(5)?,
                    source_input_id: r.get(6)?,
                    created_at_ms: r.get(7)?,
                })
            })
            .map_err(|e| format!("query rule revisions failed: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("read rule revision row failed: {e}"))?);
        }
        Ok(out)
    }
}

fn row_to_rule(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoutineLastingRule> {
    Ok(RoutineLastingRule {
        rule_id: r.get(0)?,
        thread_id: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        version: r.get(4)?,
        active: r.get::<_, i64>(5)? != 0,
        source_input_id: r.get(6)?,
        created_at_ms: r.get(7)?,
        updated_at_ms: r.get(8)?,
    })
}

fn normalized_rule_hash(body: &str) -> String {
    let collapsed = body
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    sha256_hex(collapsed.as_bytes())
}
