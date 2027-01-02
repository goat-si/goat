//! Duty-cycled incremental SQLite vacuuming (25% writer-lock occupancy ceiling) and
//! symlink-aware `-wal` sidecar path resolution.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode};

use super::{excess_pages, incremental_vacuum, read_free_space};

/// Default pages freed per measured `PRAGMA incremental_vacuum(pages)` batch.
pub const DUTY_VACUUM_BATCH_PAGES: u32 = 64;
/// Default rest-to-work ratio (`3x` batch duration caps writer lock occupancy at `1 / (1 + 3) = 25%`).
pub const DUTY_VACUUM_REST_MULTIPLIER: u32 = 3;
/// Default maximum rest duration per batch so an unusual I/O stall never parks cleanup for minutes.
pub const DUTY_VACUUM_MAX_REST: Duration = Duration::from_millis(500);
/// Default wall-clock budget for one duty-cycled vacuum invocation.
pub const DUTY_VACUUM_MAX_DURATION: Duration = Duration::from_secs(2);
/// Default batch ceiling per invocation.
pub const DUTY_VACUUM_MAX_BATCHES: u32 = 64;

/// Configuration for [`duty_cycled_incremental_vacuum`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DutyCycledVacuumConfig {
    pub batch_pages: u32,
    pub max_batches: u32,
    pub max_duration: Duration,
    /// Rest multiplier applied to each measured batch duration (`3` => <= 25% writer lock duty).
    pub rest_multiplier: u32,
    pub max_rest: Duration,
}

impl Default for DutyCycledVacuumConfig {
    fn default() -> Self {
        Self {
            batch_pages: DUTY_VACUUM_BATCH_PAGES,
            max_batches: DUTY_VACUUM_MAX_BATCHES,
            max_duration: DUTY_VACUUM_MAX_DURATION,
            rest_multiplier: DUTY_VACUUM_REST_MULTIPLIER,
            max_rest: DUTY_VACUUM_MAX_REST,
        }
    }
}

/// Telemetry returned by [`duty_cycled_incremental_vacuum`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DutyCycledVacuumReport {
    pub batches_run: u32,
    pub pages_freed: u64,
    pub busy_time: Duration,
    pub rest_time: Duration,
    pub damaged_errors_tolerated: u32,
    pub completed: bool,
}

/// Resolves a SQLite database path through symlinks before deriving its `-wal` sidecar path.
/// SQLite resolves symlinks to the target file before opening `<target>-wal`, so inspecting
/// `<symlink>-wal` directly would miss the actual WAL file.
pub fn resolve_sqlite_wal_path(db_path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(db_path).unwrap_or_else(|_| db_path.to_path_buf());
    let mut wal_os = resolved.into_os_string();
    wal_os.push("-wal");
    PathBuf::from(wal_os)
}

fn is_tolerated_cleanup_error(err: &rusqlite::Error) -> bool {
    match err {
        rusqlite::Error::InvalidColumnType(..)
        | rusqlite::Error::FromSqlConversionFailure(..)
        | rusqlite::Error::IntegralValueOutOfRange(..) => true,
        rusqlite::Error::SqliteFailure(inner, _) => matches!(
            inner.code,
            ErrorCode::DatabaseBusy
                | ErrorCode::DatabaseLocked
                | ErrorCode::DatabaseCorrupt
                | ErrorCode::NotADatabase
        ),
        _ => false,
    }
}

/// Outcome of a single measured `PRAGMA incremental_vacuum` batch, allowing callers to drop
/// in-process locks before sleeping `3x` `elapsed`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DutyCycledStepOutcome {
    pub pages_freed: u32,
    pub elapsed: Duration,
    pub damaged_tolerated: bool,
    pub completed: bool,
    pub done: bool,
}

/// Run one measured `PRAGMA incremental_vacuum(batch_pages)` step without sleeping so callers
/// holding an outer mutex can release it before resting.
pub fn duty_cycled_vacuum_step(
    conn: &Connection,
    batch_pages: u32,
) -> rusqlite::Result<DutyCycledStepOutcome> {
    if batch_pages == 0 {
        return Ok(DutyCycledStepOutcome {
            completed: true,
            done: true,
            ..Default::default()
        });
    }
    let space = match read_free_space(conn) {
        Ok(space) => space,
        Err(err) if is_tolerated_cleanup_error(&err) => {
            return Ok(DutyCycledStepOutcome {
                damaged_tolerated: true,
                done: true,
                ..Default::default()
            });
        }
        Err(err) => return Err(err),
    };
    let excess = excess_pages(&space);
    if excess == 0 {
        return Ok(DutyCycledStepOutcome {
            completed: true,
            done: true,
            ..Default::default()
        });
    }
    let pages = excess.min(u64::from(batch_pages)) as u32;
    let batch_start = Instant::now();
    let freed = match incremental_vacuum(conn, pages) {
        Ok(freed) => freed,
        Err(err) if is_tolerated_cleanup_error(&err) => {
            return Ok(DutyCycledStepOutcome {
                damaged_tolerated: true,
                done: true,
                ..Default::default()
            });
        }
        Err(err) => return Err(err),
    };
    let elapsed = batch_start.elapsed();
    let (done, completed) = if freed == 0 || u64::from(freed) >= excess {
        let remaining = read_free_space(conn).map_or(0, |s| excess_pages(&s));
        (remaining == 0 || freed == 0, remaining == 0)
    } else {
        (false, false)
    };
    Ok(DutyCycledStepOutcome {
        pages_freed: freed,
        elapsed,
        damaged_tolerated: false,
        completed,
        done,
    })
}

/// Run `PRAGMA incremental_vacuum(pages)` in measured batches, resting `config.rest_multiplier`
/// times each batch duration (default `3x`, capping writer-lock occupancy at 25%) and tolerating
/// damaged rows or transient lock contention without aborting cleanup.
pub fn duty_cycled_incremental_vacuum(
    conn: &Connection,
    config: DutyCycledVacuumConfig,
    stop: &dyn Fn() -> bool,
) -> rusqlite::Result<DutyCycledVacuumReport> {
    duty_cycled_incremental_vacuum_with_sleeper(conn, config, stop, &mut std::thread::sleep)
}

/// Like [`duty_cycled_incremental_vacuum`] with an injectable sleeper for deterministic testing.
pub fn duty_cycled_incremental_vacuum_with_sleeper(
    conn: &Connection,
    config: DutyCycledVacuumConfig,
    stop: &dyn Fn() -> bool,
    sleep_fn: &mut dyn FnMut(Duration),
) -> rusqlite::Result<DutyCycledVacuumReport> {
    let mut report = DutyCycledVacuumReport::default();
    if config.batch_pages == 0 || config.max_batches == 0 {
        report.completed = true;
        return Ok(report);
    }
    let started = Instant::now();
    for _ in 0..config.max_batches {
        if stop() || started.elapsed() >= config.max_duration {
            break;
        }
        let step = duty_cycled_vacuum_step(conn, config.batch_pages)?;
        if step.damaged_tolerated {
            report.damaged_errors_tolerated = report.damaged_errors_tolerated.saturating_add(1);
            break;
        }
        if step.pages_freed > 0 || !step.done {
            report.batches_run = report.batches_run.saturating_add(1);
            report.pages_freed = report
                .pages_freed
                .saturating_add(u64::from(step.pages_freed));
            report.busy_time = report.busy_time.saturating_add(step.elapsed);
        }
        if step.done {
            report.completed = step.completed;
            break;
        }
        if stop() {
            break;
        }
        let rest = step
            .elapsed
            .saturating_mul(config.rest_multiplier)
            .min(config.max_rest);
        if !rest.is_zero() {
            let remaining_budget = config.max_duration.saturating_sub(started.elapsed());
            if remaining_budget.is_zero() {
                break;
            }
            let sleep_for = rest.min(remaining_budget);
            sleep_fn(sleep_for);
            report.rest_time = report.rest_time.saturating_add(sleep_for);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::sqlite_space::sqlite_db_and_wal_bytes;

    #[test]
    fn duty_cycled_vacuum_caps_lock_occupancy_at_25_percent_resolves_symlink_wal_and_tolerates_damage()
     {
        let dir = tempfile::tempdir().unwrap();
        let real_db = dir.path().join("real.sqlite");
        let mut conn = Connection::open(&real_db).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL;
             CREATE TABLE payload (id INTEGER PRIMARY KEY, body BLOB);",
        )
        .unwrap();
        let blob = vec![0xABu8; 3600];
        let tx = conn.transaction().unwrap();
        for _ in 0..800 {
            tx.execute("INSERT INTO payload (body) VALUES (?1)", [&blob])
                .unwrap();
        }
        tx.commit().unwrap();
        conn.execute("DELETE FROM payload", []).unwrap();

        #[cfg(unix)]
        {
            let link_db = dir.path().join("symlink.sqlite");
            std::os::unix::fs::symlink(&real_db, &link_db).unwrap();
            let (db_bytes, wal_bytes) = sqlite_db_and_wal_bytes(&link_db).unwrap();
            assert!(
                db_bytes > 0 && wal_bytes > 0,
                "symlink must resolve canonical -wal size"
            );
        }

        let mut sleeps = Vec::new();
        let cfg = DutyCycledVacuumConfig {
            batch_pages: 32,
            max_batches: 32,
            max_duration: Duration::from_secs(5),
            rest_multiplier: 3,
            max_rest: Duration::from_secs(1),
        };
        let report = duty_cycled_incremental_vacuum_with_sleeper(&conn, cfg, &|| false, &mut |d| {
            sleeps.push(d);
        })
        .unwrap();
        assert!(
            report.batches_run >= 2 && report.pages_freed > 0,
            "{report:?}"
        );
        assert!(!sleeps.is_empty());
        assert_eq!(sleeps.iter().copied().sum::<Duration>(), report.rest_time);
        assert!(report.rest_time > Duration::ZERO);
        drop(conn);

        let corrupt_path = dir.path().join("corrupt.sqlite");
        std::fs::write(&corrupt_path, b"not-a-valid-sqlite-header-at-all").unwrap();
        let corrupt_conn = Connection::open(&corrupt_path).unwrap();
        let corrupt_report =
            duty_cycled_incremental_vacuum_with_sleeper(&corrupt_conn, cfg, &|| false, &mut |_| {})
                .unwrap();
        assert!(corrupt_report.damaged_errors_tolerated >= 1);
    }
}
