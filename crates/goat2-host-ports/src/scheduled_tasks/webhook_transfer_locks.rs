//! Transfer ownership of a webhook task in `scheduled-tasks.sqlite` (`webhook_transfer_locks`) and the
//! process-wide lock that serializes owner routine writes with an export. Part of [`super`].

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{ScheduleError, db_err, open, read_task};

/// The process-wide lock that serializes owner routine writes, from their task commit through their gateway sync,
/// for one data directory. [`crate::scheduled_tasks::ScheduledTaskService`] holds it for every routine write, and a source export
/// holds it while it takes the task lock and the gateway fence, so an export never lands between an owner write's
/// commit and its gateway sync (the bundle's URL token and gateway secret stay one pair).
pub fn owner_webhook_writes(data_dir: &Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex, OnceLock};
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    Arc::clone(locks.entry(key).or_default())
}

/// Source side, before the gateway fence: `transfer_id` takes the webhook task, so owner writes (update, token
/// rotation, delete) are refused before they commit until [`release_webhook_task_lock`] (abort) or retirement.
/// Idempotent for the same transfer. Taken in a write transaction, so an owner write either committed before it
/// (and the export's later snapshot carries it) or is refused.
pub fn lock_webhook_task_for_export(
    data_dir: &Path,
    task_id: &str,
    transfer_id: &str,
) -> Result<(), ScheduleError> {
    let mut conn = open(data_dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_err)?;
    if read_task(&tx, task_id)?.is_none() {
        return Err(ScheduleError::NotFound("webhook task not found".into()));
    }
    take_transfer_lock(&tx, task_id, transfer_id, LOCK_SOURCE)?;
    tx.commit().map_err(db_err)
}

/// Source side, abort: hand the task back to its owner. Returns whether this transfer held it.
pub fn release_webhook_task_lock(
    data_dir: &Path,
    task_id: &str,
    transfer_id: &str,
) -> Result<bool, ScheduleError> {
    let conn = open(data_dir)?;
    let n = conn
        .execute(
            "DELETE FROM webhook_transfer_locks WHERE task_id = ?1 AND transfer_id = ?2",
            params![task_id, transfer_id],
        )
        .map_err(db_err)?;
    Ok(n > 0)
}

/// The transfer holding a webhook task, as `(transfer_id, role)` with role `source` or `target`.
pub fn webhook_task_transfer_lock(
    data_dir: &Path,
    task_id: &str,
) -> Result<Option<(String, String)>, ScheduleError> {
    let conn = open(data_dir)?;
    transfer_lock_of(&conn, task_id)
}

const LOCK_SOURCE: &str = "source";
pub(super) const LOCK_TARGET: &str = "target";

pub(super) fn transfer_lock_of(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<(String, String)>, ScheduleError> {
    conn.query_row(
        "SELECT transfer_id, role FROM webhook_transfer_locks WHERE task_id = ?1",
        params![task_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn take_transfer_lock(
    tx: &Transaction<'_>,
    task_id: &str,
    transfer_id: &str,
    role: &str,
) -> Result<(), ScheduleError> {
    match transfer_lock_of(tx, task_id)? {
        Some((holder, held_role)) if holder == transfer_id && held_role == role => Ok(()),
        Some(_) => Err(ScheduleError::Conflict(
            "another transfer holds this webhook task".into(),
        )),
        None => {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            tx.execute(
                "INSERT INTO webhook_transfer_locks (task_id, transfer_id, role, created_at_ms) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![task_id, transfer_id, role, now_ms],
            )
            .map_err(db_err)?;
            Ok(())
        }
    }
}
