//! Checks FTS5 tables and fills damaged ones again from the rows they index.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};

/// SQLite asks the progress handler this often, in virtual machine steps. The check spends a few steps on each block it
/// reads, so this is every few dozen blocks.
const PROGRESS_STEPS: i32 = 100;

/// What [heal_fts] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtsHealth {
    Healthy,
    /// The tables were damaged. They were emptied, filled again and passed the check.
    Repaired,
    /// The time for the check ran out, or the stop flag was set. Nothing was changed.
    Stopped,
    /// The tables are damaged and cannot be repaired in place: the caller recreates the file.
    Beyond,
}

/// How [heal_fts] learns whether the tables are damaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtsCheck {
    /// FTS5's integrity check, for at most this long.
    Within(Duration),
    /// A read or write just failed with [is_damage]: no check is needed.
    KnownDamaged,
}

/// Runs FTS5's integrity check on `tables`, as long as `check` allows. When one is damaged, empties all of them,
/// calls `refill` in the same transaction, checks again and commits. Any failure rolls everything back. `stop` ends the
/// check and the repair within a moment, so a shutdown never waits for either.
///
/// The check compares each index with itself, not with the rows it was made from.
pub fn heal_fts(
    conn: &mut Connection,
    tables: &[&str],
    check: FtsCheck,
    stop: &Arc<AtomicBool>,
    refill: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<()>,
) -> rusqlite::Result<FtsHealth> {
    // A small index is checked without a single question to the handler.
    if stop.load(Ordering::SeqCst) {
        return Ok(FtsHealth::Stopped);
    }
    let checked = match check {
        FtsCheck::KnownDamaged => None,
        FtsCheck::Within(limit) => {
            interrupt_when(conn, stop, Some(Instant::now() + limit))?;
            Some(integrity(conn, tables))
        }
    };
    interrupt_when(conn, stop, None)?;
    let healed = match checked {
        Some(Ok(())) => Ok(FtsHealth::Healthy),
        None => repair(conn, tables, refill),
        // A damaged length makes the check ask for more memory than there is.
        Some(Err(why)) if is_damage(&why) || out_of_memory(&why) => repair(conn, tables, refill),
        Some(Err(why)) => Err(why),
    };
    conn.progress_handler(0, None::<fn() -> bool>)?;
    match healed {
        Err(why) if why.sqlite_error_code() == Some(ErrorCode::OperationInterrupted) => {
            Ok(FtsHealth::Stopped)
        }
        Err(why) if is_damage(&why) => Ok(FtsHealth::Beyond),
        other => other,
    }
}

/// True for the errors of a damaged database or index.
pub fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn out_of_memory(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(ErrorCode::OutOfMemory)
}

fn interrupt_when(
    conn: &Connection,
    stop: &Arc<AtomicBool>,
    until: Option<Instant>,
) -> rusqlite::Result<()> {
    let stop = stop.clone();
    conn.progress_handler(
        PROGRESS_STEPS,
        Some(move || {
            stop.load(Ordering::SeqCst) || until.is_some_and(|until| Instant::now() >= until)
        }),
    )
}

fn command(conn: &Connection, table: &str, command: &str) -> rusqlite::Result<()> {
    let table = table.replace('"', "\"\"");
    conn.execute(
        &format!("INSERT INTO \"{table}\"(\"{table}\") VALUES (?1)"),
        [command],
    )?;
    Ok(())
}

fn integrity(conn: &Connection, tables: &[&str]) -> rusqlite::Result<()> {
    tables
        .iter()
        .try_for_each(|table| command(conn, table, "integrity-check"))
}

fn repair(
    conn: &mut Connection,
    tables: &[&str],
    refill: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<()>,
) -> rusqlite::Result<FtsHealth> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for table in tables {
        command(&tx, table, "delete-all")?;
    }
    refill(&tx)?;
    integrity(&tx, tables)?;
    tx.commit()?;
    Ok(FtsHealth::Repaired)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: FtsCheck = FtsCheck::Within(Duration::from_secs(30));

    fn index(path: &std::path::Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = DELETE;
             CREATE TABLE rows (id INTEGER PRIMARY KEY, text TEXT);
             CREATE VIRTUAL TABLE search USING fts5(
               text, content = '', contentless_delete = 1, tokenize = 'trigram');",
        )
        .unwrap();
        for n in 0..400 {
            let text = format!("message number {n} about penguins {}", n * 7919);
            conn.execute("INSERT INTO rows VALUES (?1, ?2)", (n, &text))
                .unwrap();
        }
        fill(&conn).unwrap();
        conn
    }

    fn fill(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO search(rowid, text) SELECT id, text FROM rows",
            [],
        )?;
        Ok(())
    }

    fn hits(conn: &Connection) -> rusqlite::Result<i64> {
        conn.query_row(
            "SELECT count(*) FROM search WHERE search MATCH 'penguins'",
            [],
            |row| row.get(0),
        )
    }

    fn damage_records(conn: &Connection) {
        let changed = conn
            .execute(
                "UPDATE search_data SET block = zeroblob(length(block)) WHERE id > 1000",
                [],
            )
            .unwrap();
        assert!(changed > 0);
    }

    fn never() -> Arc<AtomicBool> {
        Arc::default()
    }

    #[test]
    fn a_healthy_index_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = index(&dir.path().join("a.sqlite"));
        let healed = heal_fts(&mut conn, &["search"], LIMIT, &never(), |_| {
            panic!("nothing to fill")
        });
        assert_eq!(healed.unwrap(), FtsHealth::Healthy);
        assert_eq!(hits(&conn).unwrap(), 400);
    }

    #[test]
    fn damaged_records_are_filled_again_from_the_rows() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = index(&dir.path().join("a.sqlite"));
        damage_records(&conn);
        assert_ne!(hits(&conn).ok(), Some(400), "the damage must matter");
        let healed = heal_fts(&mut conn, &["search"], LIMIT, &never(), |tx| fill(tx));
        assert_eq!(healed.unwrap(), FtsHealth::Repaired);
        assert_eq!(hits(&conn).unwrap(), 400);
    }

    #[test]
    fn a_stop_leaves_the_file_as_it_was_and_the_connection_usable() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = index(&dir.path().join("a.sqlite"));
        damage_records(&conn);
        let stop = never();
        let flag = stop.clone();
        let healed = heal_fts(&mut conn, &["search"], LIMIT, &stop, |tx| {
            flag.store(true, Ordering::SeqCst);
            fill(tx)
        });
        assert_eq!(healed.unwrap(), FtsHealth::Stopped);
        stop.store(false, Ordering::SeqCst);
        let healed = heal_fts(&mut conn, &["search"], LIMIT, &stop, |tx| fill(tx));
        assert_eq!(healed.unwrap(), FtsHealth::Repaired);
        assert_eq!(hits(&conn).unwrap(), 400, "no handler is left behind");
    }

    #[test]
    fn a_large_index_is_left_in_the_middle_of_its_check_or_its_repair() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = index(&dir.path().join("a.sqlite"));
        conn.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1000 UNION ALL SELECT i + 1 FROM n WHERE i < 30000)
             INSERT INTO rows SELECT i, 'penguins ' || hex(randomblob(60)) FROM n;
             INSERT INTO search(rowid, text) SELECT id, text FROM rows WHERE id >= 1000;",
        )
        .unwrap();
        let limit = FtsCheck::Within(Duration::from_millis(1));
        let healed = heal_fts(&mut conn, &["search"], limit, &never(), |tx| fill(tx));
        assert_eq!(healed.unwrap(), FtsHealth::Stopped);

        damage_records(&conn);
        let stop = never();
        let flag = stop.clone();
        let mut filled = 0;
        let healed = heal_fts(&mut conn, &["search"], LIMIT, &stop, |tx| {
            let mut insert =
                tx.prepare("INSERT INTO search(rowid, text) VALUES (?1, 'penguins')")?;
            for row in 0..30_000 {
                if row == 100 {
                    flag.store(true, Ordering::SeqCst);
                }
                insert.execute([row])?;
                filled = row;
            }
            Ok(())
        });
        assert_eq!(healed.unwrap(), FtsHealth::Stopped);
        assert!(filled < 1_000, "went on to row {filled}");
    }

    #[test]
    fn a_damaged_page_that_cannot_be_emptied_is_reported_and_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sqlite");
        let conn = index(&path);
        let page: i64 = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = 'search_data'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let size: i64 = conn
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .unwrap();
        drop(conn);
        let mut bytes = std::fs::read(&path).unwrap();
        let start = usize::try_from((page - 1) * size).unwrap();
        bytes[start..start + usize::try_from(size).unwrap()].fill(0xff);
        std::fs::write(&path, bytes).unwrap();

        let mut conn = Connection::open(&path).unwrap();
        let healed = heal_fts(&mut conn, &["search"], LIMIT, &never(), |tx| fill(tx));
        assert_eq!(healed.unwrap(), FtsHealth::Beyond);
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM rows", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 400);
    }

    #[test]
    fn reported_damage_is_repaired_without_a_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = index(&dir.path().join("a.sqlite"));
        let mut filled = false;
        let healed = heal_fts(
            &mut conn,
            &["search"],
            FtsCheck::KnownDamaged,
            &never(),
            |tx| {
                filled = true;
                fill(tx)
            },
        );
        assert_eq!(healed.unwrap(), FtsHealth::Repaired);
        assert!(filled);
        assert_eq!(hits(&conn).unwrap(), 400);
    }
}
