//! Recursively-protected step retention index for completed tool outputs and reasoning on idle threads.
//!
//! Prunes old completed tool-output and reasoning index rows from `prunable_steps` on idle threads
//! (> N days; shorter for subagents) without unlinking user-visible log or blob files on disk,
//! while recursively protecting:
//! - active threads (`active_run != 0`)
//! - side chats (`side_chat_of_thread_id IS NOT NULL`) and their owning threads
//! - pending transfers / provider handoffs (`has_pending_transfer != 0`)
//! - fork ancestors (`WITH RECURSIVE` up `forked_from_thread_id`)
//! - parent threads of protected subagents
//! - failed steps (`failed != 0`)
//! - recording references (`has_recording_ref != 0` on step or thread)
//!
//! Every batch runs inside a `BEGIN IMMEDIATE` `DELETE ... RETURNING` transaction that re-verifies
//! the full recursive protection set atomically under SQLite's write lock, preventing concurrent
//! wake or fork races from pruning a newly protected thread.

use std::time::Duration;

use goat2_contracts::{Fold, ItemCompleted, ThreadCard, ThreadKind, TurnItemBody, TurnItemStatus};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::Result;
use crate::index::is_damaged_row;

/// Additive retention tables stored in `cards.sqlite` without bumping `SCHEMA_VERSION`.
pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS thread_lineage_state (
      thread_id TEXT PRIMARY KEY,
      is_subagent INTEGER NOT NULL DEFAULT 0,
      active_run INTEGER NOT NULL DEFAULT 0,
      parent_thread_id TEXT,
      forked_from_thread_id TEXT,
      side_chat_of_thread_id TEXT,
      has_pending_transfer INTEGER NOT NULL DEFAULT 0,
      has_recording_ref INTEGER NOT NULL DEFAULT 0,
      updated_at_ms INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS prunable_steps (
      thread_id TEXT NOT NULL,
      seq INTEGER NOT NULL,
      item_id TEXT NOT NULL,
      step_kind TEXT NOT NULL,
      failed INTEGER NOT NULL DEFAULT 0,
      has_recording_ref INTEGER NOT NULL DEFAULT 0,
      blob_path TEXT,
      size_bytes INTEGER NOT NULL DEFAULT 0,
      completed_at_ms INTEGER NOT NULL,
      PRIMARY KEY (thread_id, seq, item_id)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS idx_prunable_steps_age
      ON prunable_steps (completed_at_ms ASC, thread_id);";

/// Retention age cutoffs and per-transaction batch cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepRetentionPolicy {
    /// Minimum idle/step age before pruning completed tool outputs/reasoning on normal threads.
    pub thread_max_age: Duration,
    /// Shorter minimum idle/step age before pruning on subagent/worker threads.
    pub subagent_max_age: Duration,
    /// Maximum step rows deleted in one `BEGIN IMMEDIATE` `DELETE ... RETURNING` transaction.
    pub batch_limit: usize,
}

impl Default for StepRetentionPolicy {
    fn default() -> Self {
        Self {
            thread_max_age: Duration::from_secs(14 * 24 * 60 * 60),
            subagent_max_age: Duration::from_secs(3 * 24 * 60 * 60),
            batch_limit: 256,
        }
    }
}

/// One step row returned by `DELETE ... RETURNING`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedStep {
    pub thread_id: String,
    pub seq: u64,
    pub item_id: String,
    pub step_kind: String,
    pub blob_path: Option<String>,
    pub size_bytes: u64,
}

/// Totals returned by step retention pruning (`Store::prune_old_steps` / [`prune_steps_batch`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepRetentionReport {
    pub steps_pruned: u64,
    pub bytes_reclaimed: u64,
    pub batches_run: u32,
    pub damaged_rows_skipped: u32,
    pub pruned: Vec<PrunedStep>,
}

/// Staged completed step waiting to be persisted into `prunable_steps`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedStep {
    pub thread_id: String,
    pub seq: u64,
    pub item_id: String,
    pub step_kind: &'static str,
    pub failed: bool,
    pub has_recording_ref: bool,
    pub blob_path: Option<String>,
    pub size_bytes: u64,
    pub completed_at_ms: i64,
}

/// Relational thread protection state derived from a thread's card and fold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadProtectionState {
    pub thread_id: String,
    pub is_subagent: bool,
    pub active_run: bool,
    pub parent_thread_id: Option<String>,
    pub forked_from_thread_id: Option<String>,
    pub side_chat_of_thread_id: Option<String>,
    pub has_pending_transfer: bool,
    pub has_recording_ref: bool,
    pub updated_at_ms: i64,
}

impl ThreadProtectionState {
    pub fn from_card_and_fold(card: &ThreadCard, fold: Option<&Fold>, active_run: bool) -> Self {
        let is_subagent = card.kind == ThreadKind::Worker || card.parent.is_some();
        let has_pending_transfer = fold.is_some_and(|f| f.pending_handoff.is_some());
        Self {
            thread_id: card.id.as_str().to_owned(),
            is_subagent,
            active_run: active_run || card.active_run_id.is_some(),
            parent_thread_id: card
                .parent
                .as_ref()
                .map(|p| p.thread_id.as_str().to_owned()),
            forked_from_thread_id: card
                .forked_from
                .as_ref()
                .map(|f| f.thread_id.as_str().to_owned()),
            side_chat_of_thread_id: card.side_chat_of.as_ref().map(|s| s.as_str().to_owned()),
            has_pending_transfer,
            has_recording_ref: false,
            updated_at_ms: parse_rfc3339_ms(&card.updated_at),
        }
    }
}

/// Parse an RFC 3339 timestamp to Unix milliseconds, returning `0` on parse failure.
pub fn parse_rfc3339_ms(raw: &str) -> i64 {
    OffsetDateTime::parse(raw, &Rfc3339)
        .ok()
        .map(|dt| (dt.unix_timestamp_nanos() / 1_000_000) as i64)
        .unwrap_or(0)
}

/// Classify a completed item for step retention indexing; returns `None` for user/assistant
/// conversation messages and control items that are never subject to step pruning.
pub fn classify_completed_step(
    thread_id: &str,
    seq: u64,
    at: &str,
    completed: &ItemCompleted,
) -> Option<StagedStep> {
    let item = &completed.item;
    let (step_kind, body_failed, body_recording, inline_bytes) = match &item.body {
        TurnItemBody::Reasoning { text, .. } => ("reasoning", false, false, text.len() as u64),
        TurnItemBody::CommandExecution {
            output,
            output_indicates_failure,
            exit_code,
            ..
        } => {
            let failed =
                *output_indicates_failure == Some(true) || exit_code.is_some_and(|code| code != 0);
            let bytes = output.as_deref().map_or(0, |s| s.len() as u64);
            ("tool_output", failed, false, bytes)
        }
        TurnItemBody::FileChange {
            diff_str, patch, ..
        } => {
            let bytes = diff_str.as_deref().map_or(0, |s| s.len() as u64)
                + patch.as_deref().map_or(0, |s| s.len() as u64);
            ("tool_output", false, false, bytes)
        }
        TurnItemBody::DynamicTool { .. }
        | TurnItemBody::WebSearch { .. }
        | TurnItemBody::FileSearch { .. } => ("tool_output", false, false, 0),
        TurnItemBody::ScreenCell { .. } => ("tool_output", false, true, 0),
        _ => return None,
    };

    let failed = body_failed
        || matches!(
            item.status,
            TurnItemStatus::Failed | TurnItemStatus::Cancelled
        );
    let blob_path = completed.blob.as_ref().map(|b| b.path.clone());
    let has_recording_ref = body_recording
        || blob_path.as_deref().is_some_and(path_references_recording)
        || completed
            .full_item
            .as_ref()
            .is_some_and(|b| path_references_recording(&b.path));
    let size_bytes = completed
        .blob
        .as_ref()
        .map_or(inline_bytes, |b| b.size_bytes.max(inline_bytes));
    let completed_at_ms = item
        .completed_at
        .as_deref()
        .map(parse_rfc3339_ms)
        .filter(|&ms| ms > 0)
        .unwrap_or_else(|| parse_rfc3339_ms(at));

    Some(StagedStep {
        thread_id: thread_id.to_owned(),
        seq,
        item_id: item.id.as_str().to_owned(),
        step_kind,
        failed,
        has_recording_ref,
        blob_path,
        size_bytes,
        completed_at_ms,
    })
}

fn path_references_recording(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("recording")
        || lower.ends_with(".mp4")
        || lower.ends_with(".webm")
        || lower.ends_with(".mov")
        || lower.ends_with(".mkv")
}

/// Column-change-guarded upsert into `thread_lineage_state` (skips B-tree rewrites on no-op).
pub(super) fn upsert_lineage_state(
    tx: &Transaction<'_>,
    state: &ThreadProtectionState,
) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "INSERT INTO thread_lineage_state (
           thread_id, is_subagent, active_run, parent_thread_id, forked_from_thread_id,
           side_chat_of_thread_id, has_pending_transfer, has_recording_ref, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(thread_id) DO UPDATE SET
           is_subagent = excluded.is_subagent,
           active_run = excluded.active_run,
           parent_thread_id = excluded.parent_thread_id,
           forked_from_thread_id = excluded.forked_from_thread_id,
           side_chat_of_thread_id = excluded.side_chat_of_thread_id,
           has_pending_transfer = excluded.has_pending_transfer,
           has_recording_ref = MAX(thread_lineage_state.has_recording_ref, excluded.has_recording_ref),
           updated_at_ms = excluded.updated_at_ms
         WHERE thread_lineage_state.is_subagent IS NOT excluded.is_subagent
            OR thread_lineage_state.active_run IS NOT excluded.active_run
            OR thread_lineage_state.parent_thread_id IS NOT excluded.parent_thread_id
            OR thread_lineage_state.forked_from_thread_id IS NOT excluded.forked_from_thread_id
            OR thread_lineage_state.side_chat_of_thread_id IS NOT excluded.side_chat_of_thread_id
            OR thread_lineage_state.has_pending_transfer IS NOT excluded.has_pending_transfer
            OR (excluded.has_recording_ref != 0 AND thread_lineage_state.has_recording_ref = 0)
            OR thread_lineage_state.updated_at_ms IS NOT excluded.updated_at_ms",
    )?;
    stmt.execute(params![
        state.thread_id,
        state.is_subagent as i64,
        state.active_run as i64,
        state.parent_thread_id,
        state.forked_from_thread_id,
        state.side_chat_of_thread_id,
        state.has_pending_transfer as i64,
        state.has_recording_ref as i64,
        state.updated_at_ms,
    ])?;
    Ok(())
}

/// Column-change-guarded upsert into `prunable_steps` (skips B-tree rewrites on no-op).
pub(super) fn upsert_prunable_steps(tx: &Transaction<'_>, steps: &[StagedStep]) -> Result<()> {
    if steps.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached(
        "INSERT INTO prunable_steps (
           thread_id, seq, item_id, step_kind, failed, has_recording_ref,
           blob_path, size_bytes, completed_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(thread_id, seq, item_id) DO UPDATE SET
           step_kind = excluded.step_kind,
           failed = excluded.failed,
           has_recording_ref = excluded.has_recording_ref,
           blob_path = excluded.blob_path,
           size_bytes = excluded.size_bytes,
           completed_at_ms = excluded.completed_at_ms
         WHERE prunable_steps.step_kind IS NOT excluded.step_kind
            OR prunable_steps.failed IS NOT excluded.failed
            OR prunable_steps.has_recording_ref IS NOT excluded.has_recording_ref
            OR prunable_steps.blob_path IS NOT excluded.blob_path
            OR prunable_steps.size_bytes IS NOT excluded.size_bytes
            OR prunable_steps.completed_at_ms IS NOT excluded.completed_at_ms",
    )?;
    for step in steps {
        stmt.execute(params![
            step.thread_id,
            i64::try_from(step.seq).unwrap_or(i64::MAX),
            step.item_id,
            step.step_kind,
            step.failed as i64,
            step.has_recording_ref as i64,
            step.blob_path,
            i64::try_from(step.size_bytes).unwrap_or(i64::MAX),
            step.completed_at_ms,
        ])?;
    }
    Ok(())
}

/// Remove a deleted thread's retention state inside the delete transaction.
pub(super) fn delete_thread(tx: &Transaction<'_>, thread_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM prunable_steps WHERE thread_id = ?1",
        params![thread_id],
    )?;
    tx.execute(
        "DELETE FROM thread_lineage_state WHERE thread_id = ?1",
        params![thread_id],
    )?;
    Ok(())
}

/// Backfill `thread_lineage_state` from `cards.doc` for any rows that predate retention tracking
/// so upgraded databases protect all existing forks, side chats, parents, and active runs.
/// Returns `Ok(false)` (fail closed) if any card cannot be decoded, so pruning skips rather than
/// risking unprotected ancestors.
pub fn backfill_lineage_state_if_needed(conn: &mut Connection) -> Result<bool> {
    let missing: i64 = conn.query_row(
        "SELECT EXISTS (
           SELECT 1 FROM cards c
           WHERE NOT EXISTS (SELECT 1 FROM thread_lineage_state t WHERE t.thread_id = c.id)
         )",
        [],
        |r| r.get(0),
    )?;
    if missing == 0 {
        return Ok(true);
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let to_backfill: Vec<(String, i64, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT c.id, c.active_run, c.doc FROM cards c
             WHERE NOT EXISTS (SELECT 1 FROM thread_lineage_state t WHERE t.thread_id = c.id)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let mut out = Vec::new();
        for row in rows {
            match row {
                Ok(entry) => out.push(entry),
                Err(_) => return Ok(false),
            }
        }
        out
    };
    let mut complete = true;
    for (_id, active_run, doc) in to_backfill {
        let Some(file) = doc.as_deref().and_then(crate::index::decode_doc) else {
            complete = false;
            continue;
        };
        let state = ThreadProtectionState::from_card_and_fold(
            &file.card,
            Some(&file.fold),
            active_run != 0,
        );
        upsert_lineage_state(&tx, &state)?;
    }
    tx.commit()?;
    Ok(complete)
}

/// Execute one atomic `BEGIN IMMEDIATE` `DELETE ... RETURNING` batch that re-verifies the entire
/// `WITH RECURSIVE` protection graph under SQLite's write lock.
pub fn prune_steps_batch(
    conn: &mut Connection,
    policy: &StepRetentionPolicy,
    now_ms: i64,
) -> Result<(Vec<PrunedStep>, u32)> {
    let thread_age_ms = i64::try_from(policy.thread_max_age.as_millis()).unwrap_or(i64::MAX);
    let subagent_age_ms = i64::try_from(policy.subagent_max_age.as_millis()).unwrap_or(i64::MAX);
    let thread_cutoff_ms = now_ms.saturating_sub(thread_age_ms);
    let subagent_cutoff_ms = now_ms.saturating_sub(subagent_age_ms);
    let limit = i64::try_from(policy.batch_limit.max(1)).unwrap_or(256);

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut pruned = Vec::new();
    let mut damaged_rows_skipped = 0u32;
    {
        let mut stmt = tx.prepare_cached(
            "WITH RECURSIVE protected_threads(thread_id) AS (
               -- Active runs, pending transfers, recording-bearing threads, and side chats.
               SELECT thread_id FROM thread_lineage_state
               WHERE active_run != 0
                  OR has_pending_transfer != 0
                  OR has_recording_ref != 0
                  OR side_chat_of_thread_id IS NOT NULL
               UNION
               -- Any thread with a durable dirty mark or active run in cards (append in flight).
               SELECT id FROM cards
               WHERE dirty != 0 OR active_run != 0
               UNION
               -- Any thread directly referenced as a fork ancestor or side-chat owner.
               SELECT forked_from_thread_id FROM thread_lineage_state
               WHERE forked_from_thread_id IS NOT NULL
               UNION
               SELECT side_chat_of_thread_id FROM thread_lineage_state
               WHERE side_chat_of_thread_id IS NOT NULL
               UNION
               -- Recursively walk up fork ancestors, parents, and side-chat owners.
               SELECT t.forked_from_thread_id
               FROM thread_lineage_state t
               JOIN protected_threads p ON t.thread_id = p.thread_id
               WHERE t.forked_from_thread_id IS NOT NULL
               UNION
               SELECT t.parent_thread_id
               FROM thread_lineage_state t
               JOIN protected_threads p ON t.thread_id = p.thread_id
               WHERE t.parent_thread_id IS NOT NULL
               UNION
               SELECT t.side_chat_of_thread_id
               FROM thread_lineage_state t
               JOIN protected_threads p ON t.thread_id = p.thread_id
               WHERE t.side_chat_of_thread_id IS NOT NULL
             )
             DELETE FROM prunable_steps
             WHERE (thread_id, seq, item_id) IN (
               SELECT s.thread_id, s.seq, s.item_id
               FROM prunable_steps s
               JOIN thread_lineage_state t ON t.thread_id = s.thread_id
               WHERE s.failed = 0
                 AND s.has_recording_ref = 0
                 AND s.thread_id NOT IN (SELECT thread_id FROM protected_threads)
                 AND (
                   (t.is_subagent = 0 AND s.completed_at_ms <= ?1 AND t.updated_at_ms <= ?1)
                   OR
                   (t.is_subagent != 0 AND s.completed_at_ms <= ?2 AND t.updated_at_ms <= ?2)
                 )
               ORDER BY s.completed_at_ms ASC
               LIMIT ?3
             )
             RETURNING thread_id, seq, item_id, step_kind, blob_path, size_bytes",
        )?;
        let mut rows = stmt.query(params![thread_cutoff_ms, subagent_cutoff_ms, limit])?;
        while let Some(row) = rows.next()? {
            let decoded: rusqlite::Result<PrunedStep> = (|| {
                let seq_raw: i64 = row.get(1)?;
                let size_raw: i64 = row.get(5)?;
                Ok(PrunedStep {
                    thread_id: row.get(0)?,
                    seq: u64::try_from(seq_raw).unwrap_or(0),
                    item_id: row.get(2)?,
                    step_kind: row.get(3)?,
                    blob_path: row.get(4)?,
                    size_bytes: u64::try_from(size_raw).unwrap_or(0),
                })
            })();
            match decoded {
                Ok(step) => pruned.push(step),
                Err(err) if is_damaged_row(&err) => {
                    damaged_rows_skipped = damaged_rows_skipped.saturating_add(1);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }
    tx.commit()?;
    Ok((pruned, damaged_rows_skipped))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use goat2_contracts::{
        ForkedFrom, ItemCompleted, ItemId, LogEvent, ParentRef, RunFinished, RunId, RunOutcome,
        RunStarted, ThreadId, ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
    };

    use super::*;
    use crate::{LINEAGE_LRU_CAPACITY, SHUTDOWN_DRAIN_BUDGET, Store, StoreOptions, test_common};

    fn completed_cmd(id: &ThreadId, run: &str, item: &str, out: &str, failed: bool) -> LogEvent {
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new(run),
            item: TurnItem {
                id: ItemId::new(item),
                thread_id: id.clone(),
                run_id: Some(RunId::new(run)),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 1,
                status: if failed {
                    TurnItemStatus::Failed
                } else {
                    TurnItemStatus::Completed
                },
                title: None,
                started_at: None,
                completed_at: None,
                updated_at: "2026-01-01T00:00:00Z".into(),
                body: TurnItemBody::CommandExecution {
                    input: "echo ok".into(),
                    command_actions: None,
                    output: Some(out.into()),
                    output_omitted: None,
                    output_indicates_failure: Some(failed),
                    exit_code: Some(if failed { 1 } else { 0 }),
                },
            },
            blob: None,
            full_item: None,
            engine_locator: None,
        }))
    }

    fn finish_turn(store: &Store, id: &ThreadId, run: &str, item: &str, out: &str, failed: bool) {
        store
            .append(
                id,
                vec![
                    LogEvent::RunStarted(RunStarted {
                        run_id: RunId::new(run),
                        input_ids: Vec::new(),
                        generation: 0,
                        engine_ref: None,
                    }),
                    completed_cmd(id, run, item, out, failed),
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId::new(run),
                        outcome: if failed {
                            RunOutcome::Failed
                        } else {
                            RunOutcome::Completed
                        },
                        reason: None,
                        stopped_by: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                ],
            )
            .unwrap();
    }

    #[test]
    fn step_retention_protects_graph_handles_concurrent_wake_fork_race_guards_upserts_and_drains() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("cards.sqlite");
        let (store, _) = Store::open(
            dir.path(),
            StoreOptions {
                fsync: false,
                ..StoreOptions::default()
            },
        )
        .unwrap();
        let (t_idle, t_sub_old, t_active, t_owner, t_side, t_root, t_mid, t_leaf) = (
            ThreadId::new("t-idle"),
            ThreadId::new("t-sub-old"),
            ThreadId::new("t-active"),
            ThreadId::new("t-side-owner"),
            ThreadId::new("t-side-chat"),
            ThreadId::new("t-fork-root"),
            ThreadId::new("t-fork-mid"),
            ThreadId::new("t-fork-leaf"),
        );
        for id in [&t_idle, &t_active, &t_owner, &t_root] {
            store
                .create_thread(Some(id.clone()), test_common::created(id.as_str(), "/tmp"))
                .unwrap();
        }
        let mut sub_c = test_common::created("subagent", "/tmp");
        sub_c.kind = ThreadKind::Worker;
        sub_c.parent = Some(ParentRef {
            thread_id: t_idle.clone(),
            by_item_id: ItemId::new("i-p"),
            wake_policy: Default::default(),
        });
        store.create_thread(Some(t_sub_old.clone()), sub_c).unwrap();
        let mut side_c = test_common::created("side", "/tmp");
        side_c.side_chat_of = Some(t_owner.clone());
        store.create_thread(Some(t_side.clone()), side_c).unwrap();
        let mut mid_c = test_common::created("mid", "/tmp");
        mid_c.forked_from = Some(ForkedFrom {
            thread_id: t_root.clone(),
            seq: 1,
            epoch: None,
            run_id: None,
        });
        store.create_thread(Some(t_mid.clone()), mid_c).unwrap();
        let mut leaf_c = test_common::created("leaf", "/tmp");
        leaf_c.forked_from = Some(ForkedFrom {
            thread_id: t_mid.clone(),
            seq: 1,
            epoch: None,
            run_id: None,
        });
        store.create_thread(Some(t_leaf.clone()), leaf_c).unwrap();

        finish_turn(&store, &t_idle, "r1", "ok-step", "big", false);
        finish_turn(&store, &t_idle, "r2", "fail-step", "err", true);
        finish_turn(&store, &t_sub_old, "rs", "sub-step", "sub", false);
        finish_turn(&store, &t_owner, "ro", "owner-step", "own", false);
        finish_turn(&store, &t_side, "rsd", "side-step", "side", false);
        finish_turn(&store, &t_root, "rr", "root-step", "root", false);
        finish_turn(&store, &t_mid, "rm", "mid-step", "mid", false);
        finish_turn(&store, &t_leaf, "rl", "leaf-step", "leaf", false);
        store
            .append(
                &t_active,
                vec![
                    LogEvent::RunStarted(RunStarted {
                        run_id: RunId::new("r-live"),
                        input_ids: Vec::new(),
                        generation: 0,
                        engine_ref: None,
                    }),
                    completed_cmd(&t_active, "r-live", "live-step", "live", false),
                ],
            )
            .unwrap();
        store.flush().unwrap();

        let leaf_lineage = store.thread_lineage(&t_leaf).unwrap();
        assert_eq!(leaf_lineage.root_thread_id, t_root);
        assert_eq!(
            leaf_lineage.fork_ancestors,
            vec![t_mid.clone(), t_root.clone()]
        );
        assert!(store.thread_lineage(&t_sub_old).unwrap().is_subagent);
        assert_eq!(LINEAGE_LRU_CAPACITY, 4_096);

        let (now_ms, day_ms): (i64, i64) = (1_800_000_000_000, 86_400_000);
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "UPDATE thread_lineage_state SET updated_at_ms = ?1",
                [now_ms - 25 * day_ms],
            )
            .unwrap();
            conn.execute(
                "UPDATE prunable_steps SET completed_at_ms = ?1",
                [now_ms - 25 * day_ms],
            )
            .unwrap();
            conn.execute(
                "UPDATE thread_lineage_state SET updated_at_ms = ?1 WHERE thread_id = 't-sub-old'",
                [now_ms - 5 * day_ms],
            )
            .unwrap();
            conn.execute(
                "UPDATE prunable_steps SET completed_at_ms = ?1 WHERE thread_id = 't-sub-old'",
                [now_ms - 5 * day_ms],
            )
            .unwrap();
            conn.execute("INSERT INTO prunable_steps (thread_id, seq, item_id, step_kind, failed, has_recording_ref, blob_path, size_bytes, completed_at_ms) VALUES ('t-idle', 999, 'rec-step', 'tool_output', 0, 1, 'blobs/rec.mp4', 4096, ?1)", [now_ms - 25 * day_ms]).unwrap();
            conn.execute("INSERT INTO thread_lineage_state (thread_id, is_subagent, active_run, has_pending_transfer, updated_at_ms) VALUES ('t-transfer', 0, 0, 1, ?1)", [now_ms - 25 * day_ms]).unwrap();
            conn.execute("INSERT INTO prunable_steps (thread_id, seq, item_id, step_kind, failed, has_recording_ref, blob_path, size_bytes, completed_at_ms) VALUES ('t-transfer', 1, 'xfer-step', 'reasoning', 0, 0, NULL, 1024, ?1)", [now_ms - 25 * day_ms]).unwrap();
        }
        // Simulate upgraded DB: drop t-side-chat's lineage row so backfill_lineage_state_if_needed
        // must reconstruct it from cards.doc before pruning (protecting t-side-owner).
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "DELETE FROM thread_lineage_state WHERE thread_id = 't-side-chat'",
                [],
            )
            .unwrap();
        }
        let policy = StepRetentionPolicy {
            thread_max_age: Duration::from_secs(14 * 86_400),
            subagent_max_age: Duration::from_secs(3 * 86_400),
            batch_limit: 64,
        };
        let report = store
            .prune_old_steps(&policy, now_ms, 8, &|| false)
            .unwrap();
        let ids: Vec<&str> = report.pruned.iter().map(|s| s.item_id.as_str()).collect();
        assert!(
            ids.contains(&"ok-step") && ids.contains(&"sub-step"),
            "{ids:?}"
        );
        for kept in [
            "fail-step",
            "rec-step",
            "xfer-step",
            "live-step",
            "side-step",
            "owner-step",
            "root-step",
            "mid-step",
        ] {
            assert!(!ids.contains(&kept), "{kept} must stay protected: {ids:?}");
        }

        // Concurrent wake / fork / dirty-mark vs retention BEGIN IMMEDIATE DELETE ... RETURNING race.
        let race_db = dir.path().join("race.sqlite");
        let mut conn = Connection::open(&race_db).unwrap();
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE cards (id TEXT PRIMARY KEY, dirty INTEGER NOT NULL DEFAULT 0, active_run INTEGER NOT NULL DEFAULT 0, doc TEXT);
             {TABLES}"
        )).unwrap();
        conn.execute("INSERT INTO thread_lineage_state (thread_id, updated_at_ms) VALUES ('t-wake', ?1), ('t-fork-target', ?1)", [now_ms - 30 * day_ms]).unwrap();
        conn.execute("INSERT INTO prunable_steps (thread_id, seq, item_id, step_kind, completed_at_ms) VALUES ('t-wake', 1, 'wake-step', 'tool_output', ?1), ('t-fork-target', 1, 'fork-step', 'reasoning', ?1)", [now_ms - 30 * day_ms]).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let (b2, db2) = (barrier.clone(), race_db.clone());
        let handle = std::thread::spawn(move || {
            let mut c2 = Connection::open(&db2).unwrap();
            c2.busy_timeout(Duration::from_secs(5)).unwrap();
            b2.wait();
            prune_steps_batch(&mut c2, &policy, now_ms).unwrap().0.len()
        });
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        barrier.wait();
        tx.execute(
            "UPDATE thread_lineage_state SET active_run = 1 WHERE thread_id = 't-wake'",
            [],
        )
        .unwrap();
        tx.execute("INSERT INTO thread_lineage_state (thread_id, forked_from_thread_id, updated_at_ms) VALUES ('t-new-fork', 't-fork-target', ?1)", [now_ms]).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            handle.join().unwrap(),
            0,
            "concurrent wake & fork must be protected"
        );

        // Column-change-guarded upsert on identical row writes 0 B-tree changes.
        let idx_conn = Connection::open(&db_path).unwrap();
        let changed = idx_conn.execute(
            "INSERT INTO cards (id, card_seq, kind, status, parent_thread_id, bot_id, project_id, cwd, archived, updated_at, dirty, creating, active_run, doc)
             SELECT id, card_seq, kind, status, parent_thread_id, bot_id, project_id, cwd, archived, updated_at, dirty, 0, active_run, doc FROM cards WHERE id = 't-idle'
             ON CONFLICT(id) DO UPDATE SET card_seq = excluded.card_seq, kind = excluded.kind, status = excluded.status, parent_thread_id = excluded.parent_thread_id,
               bot_id = excluded.bot_id, project_id = excluded.project_id, cwd = excluded.cwd, archived = excluded.archived, updated_at = excluded.updated_at,
               dirty = excluded.dirty, creating = 0, active_run = excluded.active_run, doc = excluded.doc
             WHERE cards.card_seq IS NOT excluded.card_seq OR cards.kind IS NOT excluded.kind OR cards.status IS NOT excluded.status
                OR cards.parent_thread_id IS NOT excluded.parent_thread_id OR cards.bot_id IS NOT excluded.bot_id OR cards.project_id IS NOT excluded.project_id
                OR cards.cwd IS NOT excluded.cwd OR cards.archived IS NOT excluded.archived OR cards.updated_at IS NOT excluded.updated_at
                OR cards.dirty IS NOT excluded.dirty OR cards.creating IS NOT 0 OR cards.active_run IS NOT excluded.active_run OR cards.doc IS NOT excluded.doc",
            [],
        ).unwrap();
        assert_eq!(
            changed, 0,
            "guarded upsert must skip unchanged row rewrites"
        );

        let drain = store.drain_writes(SHUTDOWN_DRAIN_BUDGET);
        assert!(drain.completed_in_budget && drain.remaining_stale == 0);
        store.close().unwrap();
    }
}
