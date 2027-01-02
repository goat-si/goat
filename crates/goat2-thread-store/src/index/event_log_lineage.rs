//! Backup-restore-safe per-boot event-log lineage (`event_log_runs` & `event_log_thread_bounds`).
//!
//! Each SQLite store open generates a cryptographically random 64-bit hex `event_log_id` and
//! records `(event_log_id, started_after = COALESCE(MAX(card_seq), 0), created_at)`, retaining
//! a bounded ring of the most recent [`MAX_EVENT_LOG_RUNS`] (1,000) runs.
//!
//! From the ascending run list, run `i` ends at `runs[i + 1].started_after` (and the active run
//! ends at `u64::MAX`). A client presenting `(sequence, Some(event_log_id))` is valid only when
//! `event_log_id` is in `run_ends` and `sequence <= run_ends[event_log_id]`. If disk state was
//! restored from an earlier backup and a subsequent boot advanced sequences past the client's
//! cursor, the restored boot records a lower `started_after`, capping the earlier run's upper
//! bound below the client's ghost turns so `holds_cursor` returns `false` and forces a clean full
//! resync.

use std::collections::HashMap;

use rusqlite::{Connection, TransactionBehavior, params};

use crate::error::Result;
use crate::fsutil::{now_rfc3339, random_u64_hex};

/// Maximum number of per-boot lineage rows retained in `event_log_runs`.
pub const MAX_EVENT_LOG_RUNS: usize = 1_000;

/// Additive SQLite tables stored in `cards.sqlite` without bumping `SCHEMA_VERSION`.
pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS event_log_runs (
      run_seq INTEGER PRIMARY KEY AUTOINCREMENT,
      event_log_id TEXT NOT NULL UNIQUE,
      started_after INTEGER NOT NULL,
      created_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS event_log_thread_bounds (
      thread_id TEXT NOT NULL,
      run_seq INTEGER NOT NULL,
      ended_at_seq INTEGER NOT NULL,
      PRIMARY KEY (thread_id, run_seq)
    ) WITHOUT ROWID;";

/// One persisted boot entry in `event_log_runs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventLogRun {
    pub run_seq: i64,
    pub event_log_id: String,
    pub started_after: u64,
    pub created_at: String,
}

/// Active host event-log lineage and per-boot sequence upper bounds.
#[derive(Debug, Clone)]
pub struct EventLogLineage {
    current_run_seq: i64,
    current_event_log_id: String,
    current_started_after: u64,
    run_ends: HashMap<String, u64>,
    run_seqs: HashMap<String, i64>,
    /// Per-thread pre-mutation sequence bounds keyed by thread ID -> sorted `(run_seq, ended_at_seq)`.
    thread_bounds: HashMap<String, Vec<(i64, u64)>>,
}

impl EventLogLineage {
    /// Ephemeral single-run lineage (used for in-memory read-only stores).
    pub fn ephemeral(started_after: u64) -> Self {
        let id = random_u64_hex();
        let mut run_ends = HashMap::with_capacity(1);
        run_ends.insert(id.clone(), u64::MAX);
        let mut run_seqs = HashMap::with_capacity(1);
        run_seqs.insert(id.clone(), 1);
        Self {
            current_run_seq: 1,
            current_event_log_id: id,
            current_started_after: started_after,
            run_ends,
            run_seqs,
            thread_bounds: HashMap::new(),
        }
    }

    /// Record a new boot run in `conn`, prune `event_log_runs` to [`MAX_EVENT_LOG_RUNS`], and
    /// compute `run_ends` across all retained runs.
    pub fn open_and_record_boot(
        conn: &mut Connection,
        started_after_override: Option<u64>,
    ) -> Result<Self> {
        conn.execute_batch(TABLES)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let started_after: u64 = match started_after_override {
            Some(v) => v,
            None => {
                let raw: i64 =
                    tx.query_row("SELECT COALESCE(MAX(card_seq), 0) FROM cards", [], |r| {
                        r.get(0)
                    })?;
                u64::try_from(raw).unwrap_or(0)
            }
        };
        let created_at = now_rfc3339()?;
        // Collision probability for 64-bit CSPRNG across 1,000 runs is ~2^-45; retry defensively
        // if an identical id is ever encountered.
        let mut current_event_log_id = random_u64_hex();
        for _ in 0..8 {
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO event_log_runs (event_log_id, started_after, created_at)
                 VALUES (?1, ?2, ?3)",
                params![
                    &current_event_log_id,
                    i64::try_from(started_after).unwrap_or(i64::MAX),
                    &created_at
                ],
            )?;
            if inserted == 1 {
                break;
            }
            current_event_log_id = random_u64_hex();
        }
        let current_run_seq: i64 = tx.query_row(
            "SELECT run_seq FROM event_log_runs WHERE event_log_id = ?1",
            params![&current_event_log_id],
            |r| r.get(0),
        )?;
        // Retain only the most recent MAX_EVENT_LOG_RUNS entries.
        tx.execute(
            "DELETE FROM event_log_runs
             WHERE run_seq NOT IN (
               SELECT run_seq FROM event_log_runs ORDER BY run_seq DESC LIMIT ?1
             )",
            params![MAX_EVENT_LOG_RUNS as i64],
        )?;
        let oldest_run_seq: i64 = tx.query_row(
            "SELECT COALESCE(MIN(run_seq), ?1) FROM event_log_runs",
            params![current_run_seq],
            |r| r.get(0),
        )?;
        tx.execute(
            "DELETE FROM event_log_thread_bounds WHERE run_seq < ?1",
            params![oldest_run_seq],
        )?;

        let runs = load_runs(&tx)?;
        let thread_bounds = load_thread_bounds(&tx)?;
        tx.commit()?;

        let (run_ends, run_seqs) = build_run_bounds(&runs);
        Ok(Self {
            current_run_seq,
            current_event_log_id,
            current_started_after: started_after,
            run_ends,
            run_seqs,
            thread_bounds,
        })
    }

    /// The active boot's cryptographically random 64-bit hex `event_log_id`.
    pub fn current_event_log_id(&self) -> &str {
        &self.current_event_log_id
    }

    /// The active boot's monotonic SQLite `run_seq`.
    pub fn current_run_seq(&self) -> i64 {
        self.current_run_seq
    }

    /// The `started_after` sequence recorded when this boot opened.
    pub fn current_started_after(&self) -> u64 {
        self.current_started_after
    }

    /// Map of `event_log_id -> max valid sequence` (active run maps to `u64::MAX`).
    pub fn run_ends(&self) -> &HashMap<String, u64> {
        &self.run_ends
    }

    /// Returns `true` when the store still holds the client's `(sequence, event_log_id)` position.
    ///
    /// - When `event_log_id` is `Some(id)`: strictly requires `id` to exist in `run_ends` AND
    ///   `sequence <= run_ends[id]`.
    /// - When `event_log_id` is `None`: explicit backward-compatible rolling-upgrade handling for
    ///   legacy clients that omit `eventLogId` (callers continue enforcing `sequence <= head`).
    pub fn holds_cursor(&self, sequence: u64, event_log_id: Option<&str>) -> bool {
        match event_log_id {
            Some(id) => self.run_ends.get(id).is_some_and(|&end| sequence <= end),
            None => true,
        }
    }

    /// Returns `true` when `event_log_id` is valid for a specific thread's per-thread sequence.
    ///
    /// - Legacy clients (`event_log_id == None`) fall back to `sequence <= current_applied_seq`.
    /// - Active boot (`id == current_event_log_id`) validates `sequence <= current_applied_seq`.
    /// - Earlier boots in the ring validate against the thread's upper sequence bound at the end
    ///   of that boot (using `boot_applied_seq` and any pre-mutation bounds recorded by later
    ///   boots), so restoring a backup and writing divergent turns always invalidates cursors
    ///   holding ghost turns past the restored sequence.
    pub fn holds_thread_cursor(
        &self,
        thread_id: &str,
        sequence: u64,
        current_applied_seq: u64,
        boot_applied_seq: u64,
        event_log_id: Option<&str>,
    ) -> bool {
        let Some(id) = event_log_id else {
            return sequence <= current_applied_seq;
        };
        let Some(&run_seq) = self.run_seqs.get(id) else {
            return false;
        };
        if id == self.current_event_log_id {
            return sequence <= current_applied_seq;
        }
        let mut upper = boot_applied_seq.min(current_applied_seq);
        if let Some(bounds) = self.thread_bounds.get(thread_id) {
            for &(bound_run_seq, ended_at_seq) in bounds {
                if bound_run_seq > run_seq {
                    upper = upper.min(ended_at_seq);
                }
            }
        }
        sequence <= upper
    }

    /// Record in memory (alongside the SQLite write) that `thread_id` was at `boot_applied_seq`
    /// before its first mutation in the current boot.
    pub fn note_thread_mutation_bound(&mut self, thread_id: &str, boot_applied_seq: u64) {
        let entry = self.thread_bounds.entry(thread_id.to_owned()).or_default();
        if entry
            .iter()
            .any(|&(run_seq, _)| run_seq == self.current_run_seq)
        {
            return;
        }
        entry.push((self.current_run_seq, boot_applied_seq));
    }

    /// Remove cached thread bounds when a thread is deleted.
    pub fn forget_thread(&mut self, thread_id: &str) {
        self.thread_bounds.remove(thread_id);
    }
}

/// Persist the thread's pre-mutation sequence bound for the current boot (idempotent via
/// `INSERT OR IGNORE`).
pub(super) fn persist_thread_mutation_bound(
    conn: &Connection,
    thread_id: &str,
    current_run_seq: i64,
    boot_applied_seq: u64,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO event_log_thread_bounds (thread_id, run_seq, ended_at_seq)
         VALUES (?1, ?2, ?3)",
        params![
            thread_id,
            current_run_seq,
            i64::try_from(boot_applied_seq).unwrap_or(i64::MAX)
        ],
    )?;
    Ok(())
}

/// Remove persisted thread bounds inside a delete transaction.
pub(super) fn delete_thread_bounds(tx: &rusqlite::Transaction<'_>, thread_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM event_log_thread_bounds WHERE thread_id = ?1",
        params![thread_id],
    )?;
    Ok(())
}

fn load_runs(conn: &Connection) -> Result<Vec<EventLogRun>> {
    let mut stmt = conn.prepare(
        "SELECT run_seq, event_log_id, started_after, created_at
         FROM event_log_runs
         ORDER BY run_seq ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let started_raw: i64 = r.get(2)?;
        Ok(EventLogRun {
            run_seq: r.get(0)?,
            event_log_id: r.get(1)?,
            started_after: u64::try_from(started_raw).unwrap_or(0),
            created_at: r.get(3)?,
        })
    })?;
    let mut out = Vec::new();
    // Tolerate an isolated damaged row rather than breaking startup.
    for run in rows.flatten() {
        out.push(run);
    }
    Ok(out)
}

fn load_thread_bounds(conn: &Connection) -> Result<HashMap<String, Vec<(i64, u64)>>> {
    let mut stmt = conn.prepare(
        "SELECT thread_id, run_seq, ended_at_seq
         FROM event_log_thread_bounds
         ORDER BY thread_id ASC, run_seq ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let ended_raw: i64 = r.get(2)?;
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            u64::try_from(ended_raw).unwrap_or(0),
        ))
    })?;
    let mut out: HashMap<String, Vec<(i64, u64)>> = HashMap::new();
    for (thread_id, run_seq, ended_at_seq) in rows.flatten() {
        out.entry(thread_id)
            .or_default()
            .push((run_seq, ended_at_seq));
    }
    Ok(out)
}

/// Build `run_ends` (`runs[i]` ends at `runs[i + 1].started_after`, active run ends at `u64::MAX`)
/// and `run_seqs` lookup maps from an ascending list of runs.
pub fn build_run_bounds(runs: &[EventLogRun]) -> (HashMap<String, u64>, HashMap<String, i64>) {
    let mut run_ends = HashMap::with_capacity(runs.len());
    let mut run_seqs = HashMap::with_capacity(runs.len());
    for (idx, run) in runs.iter().enumerate() {
        let end = runs
            .get(idx + 1)
            .map_or(u64::MAX, |next| next.started_after);
        run_ends.insert(run.event_log_id.clone(), end);
        run_seqs.insert(run.event_log_id.clone(), run.run_seq);
    }
    (run_ends, run_seqs)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use goat2_contracts::{
        CardCursor, ItemCompleted, ItemId, LogEvent, ResetReason, RunFinished, RunId, RunOutcome,
        RunStarted, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
    };

    use super::*;
    use crate::{Store, StoreOptions, test_common};

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let target = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir_recursive(&entry.path(), &target);
            } else if entry.file_type().unwrap().is_file() && entry.file_name() != "store.lock" {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    fn finish_turn(store: &Store, id: &ThreadId, run: &str, item: &str, output: &str) {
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
                            status: TurnItemStatus::Completed,
                            title: None,
                            started_at: None,
                            completed_at: None,
                            updated_at: "2026-01-01T00:00:00Z".into(),
                            body: TurnItemBody::CommandExecution {
                                input: "echo ok".into(),
                                command_actions: None,
                                output: Some(output.into()),
                                output_omitted: None,
                                output_indicates_failure: Some(false),
                                exit_code: Some(0),
                            },
                        },
                        blob: None,
                        full_item: None,
                        engine_locator: None,
                    })),
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId::new(run),
                        outcome: RunOutcome::Completed,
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
    fn event_log_lineage_retains_bounded_1000_run_ring_and_computes_exact_run_ends() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE cards (id TEXT PRIMARY KEY, card_seq INTEGER NOT NULL DEFAULT 0);",
        )
        .unwrap();
        let mut evicted_ids = Vec::new();
        let mut last = None;
        for i in 0..(MAX_EVENT_LOG_RUNS + 15) {
            let l =
                EventLogLineage::open_and_record_boot(&mut conn, Some((i as u64) * 10)).unwrap();
            if i < 15 {
                evicted_ids.push(l.current_event_log_id().to_owned());
            }
            last = Some(l);
        }
        let lineage = last.unwrap();
        assert_eq!(lineage.run_ends().len(), MAX_EVENT_LOG_RUNS);
        for evicted in &evicted_ids {
            assert!(!lineage.holds_cursor(0, Some(evicted)));
        }
        assert_eq!(
            lineage.run_ends().get(lineage.current_event_log_id()),
            Some(&u64::MAX)
        );
        let (ends, _) = build_run_bounds(&[
            EventLogRun {
                run_seq: 1,
                event_log_id: "0000000000000001".into(),
                started_after: 0,
                created_at: "2026-01-01T00:00:00Z".into(),
            },
            EventLogRun {
                run_seq: 2,
                event_log_id: "0000000000000002".into(),
                started_after: 42,
                created_at: "2026-01-02T00:00:00Z".into(),
            },
        ]);
        assert_eq!(ends.get("0000000000000001"), Some(&42));
        assert_eq!(ends.get("0000000000000002"), Some(&u64::MAX));
    }

    #[test]
    fn backup_rollback_invalidates_ghost_turn_cursor_while_ordinary_restart_and_legacy_clients_resume()
     {
        let (live_dir, backup_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let opts = || StoreOptions {
            fsync: false,
            ..StoreOptions::default()
        };
        let tid = ThreadId::new("thr-backup-lineage");

        let (store1, _) = Store::open(live_dir.path(), opts()).unwrap();
        let boot1_id = store1.event_log_id();
        assert_eq!(boot1_id.len(), 16);
        assert!(
            boot1_id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        store1
            .create_thread(Some(tid.clone()), test_common::created("Lineage", "/tmp"))
            .unwrap();
        finish_turn(&store1, &tid, "r1", "i1", "turn-1");
        let seq_boot1 = store1.card(&tid).unwrap().unwrap().applied_seq;
        store1.close().unwrap();

        let (store2, _) = Store::open(live_dir.path(), opts()).unwrap();
        let boot2_id = store2.event_log_id();
        assert_ne!(boot2_id, boot1_id);
        finish_turn(&store2, &tid, "r2", "i2", "turn-2");
        store2.flush().unwrap();
        let (seq_backup, card_backup) = (
            store2.card(&tid).unwrap().unwrap().applied_seq,
            store2.card_head(),
        );
        assert!(store2.holds_thread_cursor(&tid, seq_boot1, Some(&boot1_id)));
        store2.close().unwrap();
        copy_dir_recursive(live_dir.path(), backup_dir.path());

        let (store2b, _) = Store::open(live_dir.path(), opts()).unwrap();
        let ghost_boot_id = store2b.event_log_id();
        finish_turn(&store2b, &tid, "r3-ghost", "i3-ghost", "ghost-turn");
        store2b.flush().unwrap();
        let (ghost_seq, ghost_card_seq) = (
            store2b.card(&tid).unwrap().unwrap().applied_seq,
            store2b.card_head(),
        );
        assert!(ghost_seq > seq_backup);
        store2b.close().unwrap();

        // Ordinary restart without rollback preserves both thread and global cursors.
        let (reopen, _) = Store::open(live_dir.path(), opts()).unwrap();
        assert!(reopen.holds_thread_cursor(&tid, ghost_seq, Some(&ghost_boot_id)));
        assert!(reopen.holds_cursor(ghost_card_seq, Some(&ghost_boot_id)));
        reopen.close().unwrap();

        // Restore backup and advance divergent turns past ghost_seq.
        let restored = tempfile::tempdir().unwrap();
        copy_dir_recursive(backup_dir.path(), restored.path());
        let (store3, _) = Store::open(restored.path(), opts()).unwrap();
        finish_turn(&store3, &tid, "r3-real", "i3-real", "divergent-a");
        finish_turn(&store3, &tid, "r4-real", "i4-real", "divergent-b");
        store3.flush().unwrap();
        assert!(store3.card(&tid).unwrap().unwrap().applied_seq > ghost_seq);

        assert!(!store3.holds_thread_cursor(&tid, ghost_seq, Some(&ghost_boot_id)));
        assert!(!store3.holds_cursor(ghost_card_seq, Some(&ghost_boot_id)));
        assert!(!store3.holds_thread_cursor(&tid, ghost_seq, Some(&boot2_id)));
        assert!(store3.holds_thread_cursor(&tid, seq_backup, Some(&boot2_id)));
        let stale = CardCursor::local(store3.index_epoch(), card_backup + 1);
        assert_eq!(
            store3
                .cards_after_with_event_log(Some(&stale), Some(&boot2_id))
                .reset,
            Some(ResetReason::EpochChanged)
        );
        assert!(store3.holds_thread_cursor(&tid, ghost_seq, None));
        assert!(store3.holds_cursor(card_backup, None));

        // Persisted event_log_thread_bounds continues rejecting ghost turns across later restarts.
        store3.close().unwrap();
        let (store4, _) = Store::open(restored.path(), opts()).unwrap();
        assert!(!store4.holds_thread_cursor(&tid, ghost_seq, Some(&boot2_id)));
        assert!(store4.holds_thread_cursor(&tid, seq_backup, Some(&boot2_id)));
        store4.close().unwrap();
    }
}
