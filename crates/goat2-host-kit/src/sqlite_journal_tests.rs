use super::*;

fn open(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.busy_timeout(std::time::Duration::from_millis(200))
        .unwrap();
    conn
}

fn synchronous(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA synchronous", [], |row| row.get(0))
        .unwrap()
}

/// A database in WAL whose rows are only in its log.
fn wal_file(path: &Path) -> Connection {
    let conn = open(path);
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (7);",
    )
    .unwrap();
    conn
}

#[test]
fn a_local_store_keeps_its_log_and_its_own_sync_level() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open(&dir.path().join("a.sqlite"));
    let journal = Journal::prepare(&conn, "test").unwrap();
    assert_eq!(journal, Journal::Wal);
    assert_eq!(journal.apply(&conn, "NORMAL").unwrap(), "wal");
    assert_eq!(synchronous(&conn), 1);
}

#[test]
fn a_shared_store_uses_a_rollback_journal_and_full_syncs() {
    let dir = tempfile::tempdir().unwrap();
    testing::share(dir.path());
    let path = dir.path().join("a.sqlite");
    let conn = open(&path);
    let journal = Journal::prepare(&conn, "test").unwrap();
    // The first page is not written yet: auto_vacuum can still be chosen.
    conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")
        .unwrap();
    assert_eq!(journal.apply(&conn, "NORMAL").unwrap(), journal.mode());
    conn.execute_batch("CREATE TABLE t (x INTEGER);").unwrap();
    assert_eq!(synchronous(&conn), 2);
    let auto_vacuum: i64 = conn
        .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .unwrap();
    assert_eq!(auto_vacuum, 2);
    drop(conn);
    assert_eq!(testing::on_disk(&path), Ok(("delete".to_owned(), false)));
}

#[test]
fn an_old_log_is_copied_into_the_file_before_anything_else() {
    let dir = tempfile::tempdir().unwrap();
    testing::share(dir.path());
    let (path, copy) = (dir.path().join("a.sqlite"), dir.path().join("b.sqlite"));
    let old = wal_file(&path);
    // As a crash leaves them: the file and its log.
    for end in ["", "-wal"] {
        let name = |p: &Path| format!("{}{end}", p.display());
        std::fs::copy(name(&path), name(&copy)).unwrap();
    }
    drop(old);
    let conn = open(&copy);
    assert_eq!(Journal::prepare(&conn, "test").unwrap(), Journal::Rollback);
    let kept: i64 = conn.query_row("SELECT x FROM t", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 7);
    assert_eq!(testing::on_disk(&copy), Ok(("delete".to_owned(), false)));
}

#[test]
fn a_file_another_connection_keeps_in_wal_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    testing::share(dir.path());
    let path = dir.path().join("a.sqlite");
    let old = wal_file(&path);
    let conn = open(&path);
    assert!(Journal::prepare(&conn, "test").is_err());
    drop((conn, old));
    // Nobody holds it now: the next open succeeds.
    let conn = open(&path);
    assert_eq!(Journal::prepare(&conn, "test").unwrap(), Journal::Rollback);
}

#[test]
fn a_second_connection_opens_beside_an_open_reader() {
    let dir = tempfile::tempdir().unwrap();
    testing::share(dir.path());
    let path = dir.path().join("a.sqlite");
    let first = open(&path);
    let journal = Journal::prepare(&first, "test").unwrap();
    journal.apply(&first, "FULL").unwrap();
    first
        .execute_batch("CREATE TABLE t (x INTEGER); BEGIN; SELECT * FROM t;")
        .unwrap();
    let second = open(&path);
    let journal = Journal::prepare(&second, "test").unwrap();
    assert_eq!(journal.apply(&second, "NORMAL").unwrap(), "delete");
    assert_eq!(synchronous(&second), 2);
}

#[test]
fn many_connections_open_one_file_at_once() {
    let dir = tempfile::tempdir().unwrap();
    testing::share(dir.path());
    let path = dir.path().join("a.sqlite");
    drop(wal_file(&path));
    let openers: Vec<_> = (0..8)
        .map(|n| {
            let path = path.clone();
            std::thread::spawn(move || {
                let conn = Connection::open(&path).unwrap();
                conn.busy_timeout(std::time::Duration::from_secs(5))?;
                let journal = Journal::prepare(&conn, "test")?;
                journal.apply(&conn, "NORMAL")?;
                conn.execute("INSERT INTO t VALUES (?1)", [n])
            })
        })
        .collect();
    for opener in openers {
        opener.join().unwrap().unwrap();
    }
    assert_eq!(testing::on_disk(&path), Ok(("delete".to_owned(), false)));
}

#[test]
fn a_database_in_memory_is_left_alone() {
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(Journal::prepare(&conn, "test").unwrap(), Journal::Wal);
}
