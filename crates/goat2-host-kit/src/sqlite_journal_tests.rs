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

#[test]
fn open_private_sqlite_nofollow_creates_private_dir_and_hardens_wal_shm_and_journal() {
    let root = tempfile::tempdir().unwrap();
    let nested_dir = root.path().join("private-sub").join("store");
    let db_path = nested_dir.join("secrets.sqlite");

    let (conn, resolved) = open_private_sqlite_nofollow(&db_path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE k (v TEXT);
         INSERT INTO k VALUES ('top-secret');",
    )
    .unwrap();
    harden_sqlite_sidecars(&resolved).unwrap();

    let wal = sqlite_sidecar_path(&resolved, "-wal");
    let shm = sqlite_sidecar_path(&resolved, "-shm");
    assert!(resolved.is_file());
    assert!(wal.is_file(), "expected -wal sidecar in WAL mode");
    assert!(shm.is_file(), "expected -shm sidecar in WAL mode");

    // Also stage a -journal file to verify rollback journal hardening alongside -wal/-shm.
    let journal = sqlite_sidecar_path(&resolved, "-journal");
    std::fs::write(&journal, b"rollback-journal").unwrap();
    harden_sqlite_sidecars(&resolved).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&nested_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for file in [&resolved, &wal, &shm, &journal] {
            assert_eq!(
                std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600,
                "expected 0600 on {}",
                file.display()
            );
        }
    }

    #[cfg(windows)]
    {
        use crate::owner_acl::{Kind, Pinned, Verdict, is_owner_only};
        assert!(is_owner_only(&nested_dir).unwrap());
        assert_eq!(
            Pinned::open_readonly(&nested_dir, Kind::Dir)
                .unwrap()
                .verdict()
                .unwrap(),
            Verdict::Exact
        );
        for file in [&resolved, &wal, &shm, &journal] {
            let pinned = Pinned::open_readonly(file, Kind::File).unwrap();
            assert_eq!(
                pinned.verdict().unwrap(),
                Verdict::Exact,
                "expected protected owner-only DACL on {}",
                file.display()
            );
        }
    }

    drop(conn);
}

#[test]
fn open_private_sqlite_nofollow_refuses_empty_and_directory_paths() {
    assert!(matches!(
        open_private_sqlite_nofollow(Path::new("")),
        Err(PrivateSqliteError::InvalidPath(_))
    ));
    let root = tempfile::tempdir().unwrap();
    let dir_target = root.path().join("db-as-dir.sqlite");
    std::fs::create_dir(&dir_target).unwrap();
    assert!(matches!(
        open_private_sqlite_nofollow(&dir_target),
        Err(PrivateSqliteError::InvalidPath(_))
    ));
    let wal_dir_db = root.path().join("wal-is-dir.sqlite");
    std::fs::create_dir(sqlite_sidecar_path(&wal_dir_db, "-wal")).unwrap();
    assert!(matches!(
        open_private_sqlite_nofollow(&wal_dir_db),
        Err(PrivateSqliteError::InvalidPath(_))
    ));
}

#[cfg(windows)]
#[test]
fn windows_open_private_sqlite_allows_junction_parent_and_refuses_junction_db_or_sidecar() {
    use crate::owner_acl::{Kind, Pinned, Verdict};

    let root = tempfile::tempdir().unwrap();
    let real_parent = root.path().join("real-parent");
    std::fs::create_dir(&real_parent).unwrap();
    let link_parent = root.path().join("link-parent");
    let mk = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link_parent)
        .arg(&real_parent)
        .output()
        .unwrap();
    assert!(mk.status.success(), "mklink /J parent failed");

    // Parent-only canonicalization succeeds when a parent directory is a junction (analogous to
    // macOS /var -> /private/var).
    let (conn, resolved) = open_private_sqlite_nofollow(&link_parent.join("ok.sqlite")).unwrap();
    conn.execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1);")
        .unwrap();
    assert_eq!(
        Pinned::open_readonly(&resolved, Kind::File)
            .unwrap()
            .verdict()
            .unwrap(),
        Verdict::Exact
    );
    drop(conn);

    // A junction at the DB path or a sidecar path must be refused fail-closed.
    let target_dir = root.path().join("jtarget");
    std::fs::create_dir(&target_dir).unwrap();
    let j_db = real_parent.join("bad.sqlite");
    let mk2 = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&j_db)
        .arg(&target_dir)
        .output()
        .unwrap();
    assert!(mk2.status.success(), "mklink /J db failed");
    assert!(matches!(
        open_private_sqlite_nofollow(&j_db),
        Err(PrivateSqliteError::InvalidPath(_))
    ));

    let j_sidecar_db = real_parent.join("bad-sidecar.sqlite");
    let j_journal = sqlite_sidecar_path(&j_sidecar_db, "-journal");
    let mk3 = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&j_journal)
        .arg(&target_dir)
        .output()
        .unwrap();
    assert!(mk3.status.success(), "mklink /J journal failed");
    assert!(matches!(
        open_private_sqlite_nofollow(&j_sidecar_db),
        Err(PrivateSqliteError::InvalidPath(_))
    ));
}

#[cfg(unix)]
#[test]
fn unix_open_private_sqlite_allows_symlink_parent_and_refuses_symlink_or_fifo_targets() {
    use std::os::unix::ffi::OsStrExt as _;

    let root = tempfile::tempdir().unwrap();
    let real_parent = root.path().join("real-parent");
    std::fs::create_dir(&real_parent).unwrap();
    let link_parent = root.path().join("link-parent");
    std::os::unix::fs::symlink(&real_parent, &link_parent).unwrap();

    let (conn, _resolved) = open_private_sqlite_nofollow(&link_parent.join("ok.sqlite")).unwrap();
    drop(conn);

    let real_file = root.path().join("real.sqlite");
    std::fs::write(&real_file, b"").unwrap();
    let sym_db = real_parent.join("sym.sqlite");
    std::os::unix::fs::symlink(&real_file, &sym_db).unwrap();
    assert!(matches!(
        open_private_sqlite_nofollow(&sym_db),
        Err(PrivateSqliteError::InvalidPath(_))
    ));

    let fifo_db = real_parent.join("fifo.sqlite");
    let fifo_c = std::ffi::CString::new(fifo_db.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        open_private_sqlite_nofollow(&fifo_db),
        Err(PrivateSqliteError::InvalidPath(_))
    ));
}

#[cfg(unix)]
#[test]
fn unix_harden_sqlite_sidecars_preserves_wal_posix_locks() {
    use std::os::unix::fs::PermissionsExt as _;

    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("locked.sqlite");
    let (conn, resolved) = open_private_sqlite_nofollow(&db_path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE t (x INTEGER);
         INSERT INTO t VALUES (1);",
    )
    .unwrap();
    let wal = sqlite_sidecar_path(&resolved, "-wal");
    let shm = sqlite_sidecar_path(&resolved, "-shm");
    assert!(wal.is_file());
    assert!(shm.is_file());

    // Loosen permissions so harden_sqlite_sidecars actually executes chmod/fchmodat.
    std::fs::set_permissions(&wal, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&shm, std::fs::Permissions::from_mode(0o644)).unwrap();

    #[cfg(target_os = "linux")]
    let locks_before = {
        use std::os::unix::fs::MetadataExt as _;
        count_proc_posix_locks(std::fs::metadata(&shm).unwrap().ino())
    };

    harden_sqlite_sidecars(&resolved).unwrap();

    assert_eq!(
        std::fs::metadata(&wal).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&shm).unwrap().permissions().mode() & 0o777,
        0o600
    );

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt as _;
        let locks_after = count_proc_posix_locks(std::fs::metadata(&shm).unwrap().ino());
        assert!(
            locks_before > 0,
            "expected SQLite to hold POSIX locks on -shm before hardening"
        );
        assert_eq!(
            locks_after, locks_before,
            "harden_sqlite_sidecars must not drop SQLite's POSIX fcntl locks on -shm"
        );
    }

    // Subsequent commits remain visible to a fresh connection on the same WAL.
    conn.execute("INSERT INTO t VALUES (2)", []).unwrap();
    let reader = Connection::open(&resolved).unwrap();
    let count: i64 = reader
        .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[cfg(target_os = "linux")]
fn count_proc_posix_locks(target_ino: u64) -> usize {
    let pid = std::process::id().to_string();
    let Ok(text) = std::fs::read_to_string("/proc/locks") else {
        return 0;
    };
    text.lines()
        .filter(|line| {
            let mut parts = line.split_whitespace();
            let (_id, kind, _mode, _access, owner_pid, dev_ino) = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            );
            kind == Some("POSIX")
                && owner_pid == Some(pid.as_str())
                && dev_ino
                    .and_then(|s| s.rsplit(':').next())
                    .and_then(|s| s.parse::<u64>().ok())
                    == Some(target_ino)
        })
        .count()
}

fn setup_incremental_db_with_freelist(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.busy_timeout(Duration::from_millis(5_000)).unwrap();
    conn.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA journal_mode = WAL;
         CREATE TABLE items (id INTEGER PRIMARY KEY, payload BLOB);
         INSERT INTO items (payload)
         SELECT zeroblob(4096) FROM (
             WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 80)
             SELECT x FROM cnt
         );
         DELETE FROM items WHERE id <= 60;",
    )
    .unwrap();
    conn
}

#[test]
fn maintain_sqlite_zero_vacuum_pages_does_not_reclaim_freelist() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("zero_vacuum.sqlite");
    let conn = setup_incremental_db_with_freelist(&db_path);

    let freelist_before: i64 = conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before maintenance, got {freelist_before}"
    );

    // SQLite treats PRAGMA incremental_vacuum(0) as an unbounded vacuum of ALL free pages;
    // maintain_sqlite(..., 0, ...) must skip vacuuming completely.
    maintain_sqlite(&conn, 0, true);

    let freelist_after: i64 = conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert_eq!(
        freelist_after, freelist_before,
        "vacuum_pages == 0 must not vacuum freelist pages (before={freelist_before}, after={freelist_after})"
    );

    let restored_timeout: i64 = conn
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .unwrap();
    assert_eq!(restored_timeout, 5_000);
}

#[test]
fn maintain_sqlite_positive_vacuum_pages_reclaims_freelist_and_truncates_wal() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("pos_vacuum.sqlite");
    let conn = setup_incremental_db_with_freelist(&db_path);
    conn.busy_timeout(Duration::from_millis(2_500)).unwrap();

    let freelist_before: i64 = conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(freelist_before > 20);

    maintain_sqlite(&conn, 256, true);

    let freelist_after: i64 = conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum(256) to free >= 20 pages (before={freelist_before}, after={freelist_after})"
    );

    let wal_path = sqlite_sidecar_path(&db_path, "-wal");
    if wal_path.exists() {
        assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0);
    }

    let restored_timeout: i64 = conn
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .unwrap();
    assert_eq!(restored_timeout, 2_500);
}

#[test]
fn quarantine_isolates_orphans_and_refuses_unsafe_files_and_missing_main() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    std::fs::write(sqlite_sidecar_path(&db, "-wal"), b"orphan").unwrap();
    let shm = sqlite_sidecar_path(&db, "-shm");
    std::fs::create_dir(&shm).unwrap();
    assert!(quarantine_orphan_sidecars(&db).is_err());
    assert!(quarantine_corrupt_sqlite(&db).is_err());
    assert_eq!(
        std::fs::read(sqlite_sidecar_path(&db, "-wal")).unwrap(),
        b"orphan"
    );
    std::fs::remove_dir(&shm).unwrap();
    std::fs::write(&shm, b"shm").unwrap();
    quarantine_orphan_sidecars(&db).unwrap();
    assert!(!sqlite_sidecar_path(&db, "-wal").exists() && !shm.exists());
    for (suffix, bytes) in [("-wal", &b"orphan"[..]), ("-shm", &b"shm"[..])] {
        assert!(std::fs::read_dir(dir.path()).unwrap().any(|entry| {
            let p = entry.unwrap().path();
            let n = p.file_name().unwrap().to_string_lossy();
            n.contains(".orphan-") && n.ends_with(suffix) && std::fs::read(p).unwrap() == bytes
        }));
    }
    std::fs::write(&db, b"main").unwrap();
    std::fs::create_dir(sqlite_sidecar_path(&db, "-journal")).unwrap();
    assert!(quarantine_orphan_sidecars(&db).is_err());
    std::fs::remove_dir(sqlite_sidecar_path(&db, "-journal")).unwrap();
    let kept = quarantine_corrupt_sqlite(&db).unwrap();
    assert_eq!(std::fs::read(&kept).unwrap(), b"main");
}
