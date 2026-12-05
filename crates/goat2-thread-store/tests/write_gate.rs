//! The write gate (goat2_win_store_write_gate, docs/lanes/goat2_win_store_write_gate.md): every
//! path that writes thread data checks the hot log's identity on the handle it acts on (or the
//! data folder's volume) before the first byte, and a read-only store writes nothing.
//!
//! These tests use only hooks that exist at 682014fef59 (fault `fail_file_id` /
//! `fake_unsupported_volume`, the compaction pause, a swapped file), so each one was run red there.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Faults, Store, StoreError, StoreOptions, testing};

fn open_opts(dir: &Path, faults: Faults, compact_bytes: u64) -> Store {
    Store::open(
        dir,
        StoreOptions {
            // One open append handle: an append to another thread closes this one, so the next
            // write must open (and check) a new handle.
            max_open_logs: 1,
            compact_bytes,
            faults,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

fn fail_file_id(store: &Store, on: bool) {
    testing::set_faults(
        store,
        Faults {
            fail_file_id: on,
            ..Default::default()
        },
    );
}

fn refused(err: &StoreError) -> bool {
    matches!(err, StoreError::CorruptLog { detail, .. } if detail.starts_with("the identity of goat.jsonl could not be read"))
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

fn thread_dir(dir: &Path, id: &str) -> PathBuf {
    dir.join("threads").join(id)
}

/// t and u exist; t's append handle was closed by an append to u.
fn two_threads(dir: &Path) -> Store {
    let store = open_opts(dir, Faults::default(), u64::MAX);
    for name in ["t", "u"] {
        store
            .create_thread(Some(tid(name)), created(name, "/w"))
            .unwrap();
    }
    store.append(&tid("t"), vec![input("i1", "one")]).unwrap();
    store.append(&tid("u"), vec![input("j1", "one")]).unwrap();
    store
}

/// #51: the dirty mark of an append is written only after the hot log passed the identity check.
/// At 682014fef59 the mark came first, so a refused append left a durable dirty row and the next
/// start reopened the thread's log.
#[test]
fn a_refused_append_leaves_no_dirty_mark() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_threads(dir.path());
    fail_file_id(&store, true);
    let err = store.append(&tid("t"), vec![renamed("x")]).unwrap_err();
    assert!(refused(&err), "{err:?}");
    testing::crash(store);
    let (_store, report) = open(dir.path());
    assert_eq!(report.logs_opened, 0, "no thread row was left dirty");
}

/// #36 / #50: blobs of an append are written only after the identity check.
#[test]
fn a_refused_append_writes_no_blob() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_threads(dir.path());
    store
        .append(&tid("t"), vec![started("r1", &["i1"]), accepted("r1")])
        .unwrap();
    store.append(&tid("u"), vec![renamed("evict t")]).unwrap();
    fail_file_id(&store, true);
    let big = "y".repeat(200 * 1024);
    let err = store
        .append(&tid("t"), vec![answer("r1", "a1", &big)])
        .unwrap_err();
    assert!(refused(&err), "{err:?}");
    assert!(files(&thread_dir(dir.path(), "t").join("blobs")).is_empty());
}

/// #37: put_blob goes through the write gate.
#[test]
fn put_blob_is_refused_without_the_log_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_threads(dir.path());
    fail_file_id(&store, true);
    let err = store.put_blob(&tid("t"), "asset", b"bytes").unwrap_err();
    assert!(refused(&err), "{err:?}");
    assert!(files(&thread_dir(dir.path(), "t").join("blobs")).is_empty());
    fail_file_id(&store, false);
    store.put_blob(&tid("t"), "asset", b"bytes").unwrap();
}

/// #30 / #32: card.json and the row are written only while the hot log passes the check.
#[test]
fn a_batched_card_write_is_refused_without_the_log_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = two_threads(dir.path());
    store
        .append(&tid("t"), vec![started("r1", &["i1"]), accepted("r1")])
        .unwrap();
    // In a run with no status change: the card write is batched until flush.
    store
        .append(&tid("t"), vec![answer("r1", "a1", "hello")])
        .unwrap();
    store.append(&tid("u"), vec![renamed("evict t")]).unwrap();
    let card = thread_dir(dir.path(), "t").join("card.json");
    let before = std::fs::read(&card).unwrap();
    fail_file_id(&store, true);
    let _ = store.flush();
    assert_eq!(std::fs::read(&card).unwrap(), before);
    fail_file_id(&store, false);
    store.flush().unwrap();
    assert_ne!(std::fs::read(&card).unwrap(), before);
}

#[derive(Clone, Copy, Debug)]
enum Damage {
    /// The last line is complete but lost its newline (verify_tail would append one: #6).
    NoNewline,
    /// Half a line after the last newline (verify_tail would back it up and cut it: #7, #8).
    Torn,
}

#[derive(Clone, Copy, Debug)]
enum Touch {
    /// A clean row: the tail is checked at first touch (ensure_ready, #14).
    Lazy,
    /// An active run: the tail is checked by startup recovery (#14 via recover_startup).
    Startup,
    /// No index: the tail is checked by the rebuild (#13).
    Rebuild,
}

fn damaged_thread(dir: &Path, damage: Damage, touch: Touch) {
    let store = open_opts(dir, Faults::default(), u64::MAX);
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store.append(&t, vec![input("i1", "one")]).unwrap();
    if matches!(touch, Touch::Startup) {
        store.append(&t, vec![started("r1", &["i1"])]).unwrap();
    }
    store.append(&t, vec![renamed("two")]).unwrap();
    testing::crash(store);
    let path = log_path(dir, "t");
    match damage {
        Damage::NoNewline => {
            let mut bytes = std::fs::read(&path).unwrap();
            assert_eq!(bytes.pop(), Some(b'\n'));
            std::fs::write(&path, bytes).unwrap();
        }
        Damage::Torn => append_raw(dir, "t", br#"{"seq":99,"at":"#),
    }
    if matches!(touch, Touch::Rebuild) {
        std::fs::remove_file(dir.join("cards.sqlite")).unwrap();
    }
}

/// #6-#8, #12-#14: a tail repair needs the identity of the handle it writes through. Without one
/// the log is left exactly as it is (no newline added, no .torn backup, no truncation).
#[test]
fn a_tail_repair_is_refused_without_the_log_identity() {
    for damage in [Damage::NoNewline, Damage::Torn] {
        for touch in [Touch::Lazy, Touch::Startup, Touch::Rebuild] {
            let dir = tempfile::tempdir().unwrap();
            damaged_thread(dir.path(), damage, touch);
            let path = log_path(dir.path(), "t");
            let before = std::fs::read(&path).unwrap();
            let opened = Store::open(
                dir.path(),
                StoreOptions {
                    faults: Faults {
                        fail_file_id: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
            if let Ok((store, _)) = &opened {
                let _ = store.card(&tid("t"));
                let _ = store.read(&tid("t"), None);
            }
            assert_eq!(
                std::fs::read(&path).unwrap(),
                before,
                "{damage:?} {touch:?}: the log changed"
            );
            assert!(
                files(&thread_dir(dir.path(), "t"))
                    .iter()
                    .all(|n| !n.contains(".torn-")),
                "{damage:?} {touch:?}: a torn backup was written"
            );
            let (store, _) = opened.expect("the store opens");
            drop(store);
            // With the identity readable the repair happens as before.
            let (store, _) = open(dir.path());
            store.card(&tid("t")).unwrap().unwrap();
            assert_ne!(
                std::fs::read(&path).unwrap(),
                before,
                "{damage:?} {touch:?}"
            );
        }
    }
}

fn fill(store: &Store, runs: std::ops::Range<usize>) {
    let t = tid("t");
    if store.card(&t).unwrap().is_none() {
        store
            .create_thread(Some(t.clone()), created("big", "/w"))
            .unwrap();
    }
    for n in runs {
        store
            .append(
                &t,
                full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900)),
            )
            .unwrap();
    }
}

fn hot_first_seq(dir: &Path) -> u64 {
    let text = log_text(dir, "t");
    let line: LogLine = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    line.seq
}

/// #9: finishing an interrupted compaction rewrites goat.jsonl; it needs the identity of the
/// handle it reads (the segments step's own baseline). Without one nothing is rewritten.
#[test]
fn an_interrupted_compaction_is_not_finished_without_the_log_identity() {
    for rebuild in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = open_opts(
            dir.path(),
            Faults {
                stop_compaction_before_swap: true,
                ..Default::default()
            },
            8 * 1024,
        );
        fill(&store, 0..12);
        assert_eq!(hot_first_seq(dir.path()), 1, "the swap did not happen");
        testing::crash(store);
        if rebuild {
            std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        }
        let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
        let store = open_opts(
            dir.path(),
            Faults {
                fail_file_id: true,
                ..Default::default()
            },
            u64::MAX,
        );
        let _ = store.card(&tid("t"));
        assert_eq!(
            std::fs::read(log_path(dir.path(), "t")).unwrap(),
            before,
            "rebuild={rebuild}"
        );
        drop(store);
        let store = open_opts(dir.path(), Faults::default(), u64::MAX);
        store.card(&tid("t")).unwrap().unwrap();
        assert_ne!(
            hot_first_seq(dir.path()),
            1,
            "finished once the identity reads"
        );
    }
}

/// #10 / #18: a compaction reads only a hot log with the identity its plan checked, and swaps only
/// while goat.jsonl still is that file. At 682014fef59 a file swapped in during the compaction was
/// sealed and swapped, and the next append trusted the new file.
#[test]
fn a_compaction_does_not_swap_a_replaced_hot_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open_opts(dir.path(), Faults::default(), 1));
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    let appender = {
        let (store, t) = (store.clone(), t.clone());
        std::thread::spawn(move || store.append(&t, full_run("r1", "i1", "go")).map(|_| ()))
    };
    reached.wait();
    testing::pause_compactions(&store, None);
    // Same bytes, another file.
    let path = log_path(dir.path(), "t");
    let copy = path.with_extension("copy");
    std::fs::write(&copy, std::fs::read(&path).unwrap()).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    let replaced = std::fs::read(&path).unwrap();
    release.wait();
    appender.join().unwrap().unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        replaced,
        "goat.jsonl was swapped"
    );
    assert_eq!(hot_first_seq(dir.path()), 1);
    let err = store.append(&t, vec![renamed("after")]).unwrap_err();
    assert!(
        matches!(&err, StoreError::CorruptLog { .. }),
        "the replaced log is not appended to: {err:?}"
    );
}

fn staged_copy(dir: &Path, id: &str) -> PathBuf {
    let staged = dir.join("threads").join(format!(".restore-staging-{id}-1"));
    copy_dir(&thread_dir(dir, id), &staged);
    staged
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// #16, #17, #23, #24: a restore publishes only a staged log whose identity was read, and nothing
/// (not the intent, not the folder) on an unsupported volume.
#[test]
fn a_restore_is_refused_without_the_log_identity_or_on_an_unsupported_volume() {
    for fault in ["fail_file_id", "fake_unsupported_volume"] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let t = tid("t");
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
        store.append(&t, vec![input("i1", "one")]).unwrap();
        let staged = staged_copy(dir.path(), "t");
        store.delete_thread(&t).unwrap();
        testing::set_faults(
            &store,
            Faults {
                fail_file_id: fault == "fail_file_id",
                fake_unsupported_volume: fault == "fake_unsupported_volume",
                ..Default::default()
            },
        );
        let err = store.restore_thread_dir(&t, &staged).unwrap_err();
        assert!(refused(&err), "{fault}: {err:?}");
        assert!(!thread_dir(dir.path(), "t").exists(), "{fault}: published");
        assert!(staged.join("goat.jsonl").exists(), "{fault}: staging moved");
        assert!(
            files(&dir.path().join("threads"))
                .iter()
                .all(|n| !n.starts_with(".restore-intent-")),
            "{fault}: intent written"
        );
        testing::set_faults(&store, Faults::default());
        store.restore_thread_dir(&t, &staged).unwrap();
        store.append(&t, vec![renamed("restored")]).unwrap();
    }
}

/// Coordinator decision 1: on an unsupported volume the store opens read-only. A run left active
/// is not settled, a torn tail is not repaired, and every thread write is refused with the move
/// hint. At 682014fef59 the settlement append failed the whole open.
#[test]
fn an_unsupported_volume_opens_read_only_and_touches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("active")), created("active", "/w"))
            .unwrap();
        store
            .append(
                &tid("active"),
                vec![input("i1", "go"), started("r1", &["i1"])],
            )
            .unwrap();
        store
            .create_thread(Some(tid("torn")), created("torn", "/w"))
            .unwrap();
        store
            .append(&tid("torn"), vec![input("j1", "one")])
            .unwrap();
        testing::crash(store);
    }
    append_raw(dir.path(), "torn", br#"{"seq":3,"at":"#);
    let snapshot = |name: &str| std::fs::read(log_path(dir.path(), name)).unwrap();
    let (active, torn) = (snapshot("active"), snapshot("torn"));
    let listing = files(&thread_dir(dir.path(), "torn"));
    let (store, _) = Store::open(
        dir.path(),
        StoreOptions {
            faults: Faults {
                fake_unsupported_volume: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("a read-only store opens");
    // Readable.
    assert!(store.card(&tid("active")).unwrap().is_some());
    assert!(store.read(&tid("torn"), None).is_ok());
    // Every write refused with the move hint.
    for err in [
        store
            .append(&tid("active"), vec![renamed("x")])
            .unwrap_err(),
        store.put_blob(&tid("torn"), "a", b"b").unwrap_err(),
        store.delete_thread(&tid("torn")).unwrap_err(),
        store
            .create_thread(Some(tid("new")), created("new", "/w"))
            .unwrap_err(),
    ] {
        assert!(refused(&err), "{err:?}");
        assert!(err.to_string().contains("exFAT"), "{err}");
    }
    store.flush().unwrap();
    drop(store);
    assert_eq!(snapshot("active"), active, "settled on a read-only store");
    assert_eq!(snapshot("torn"), torn, "repaired on a read-only store");
    assert_eq!(files(&thread_dir(dir.path(), "torn")), listing);
    assert!(thread_dir(dir.path(), "torn").exists());
}

/// #50: startup settlement goes through the write gate; a refusal (identity unavailable) leaves the
/// thread unsettled instead of failing the whole open (at 682014fef59 `Store::open` failed).
#[test]
fn a_refused_settlement_does_not_fail_the_open() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        store
            .append(&tid("t"), vec![input("i1", "go"), started("r1", &["i1"])])
            .unwrap();
        testing::crash(store);
    }
    let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
    let (store, report) = Store::open(
        dir.path(),
        StoreOptions {
            faults: Faults {
                fail_file_id: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("the store opens");
    assert!(report.settled.is_empty());
    assert_eq!(std::fs::read(log_path(dir.path(), "t")).unwrap(), before);
    drop(store);
    let (_store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1, "settled once the identity reads");
}

/// #10: after this store's own compaction swap the thread's identity is the new file's, read on
/// its handle before it was written; it never goes back to None (at 682014fef59 it did, and the
/// next append trusted whatever file it opened).
#[test]
fn a_compaction_swap_records_the_new_files_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_opts(dir.path(), Faults::default(), 1);
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let before = testing::log_identity(&store, &t).expect("identity after create");
    store.append(&t, full_run("r1", "i1", "go")).unwrap();
    assert_ne!(hot_first_seq(dir.path()), 1, "compacted");
    let after = testing::log_identity(&store, &t).expect("identity after the swap");
    assert_ne!(before, after);
}

/// Every file under `dir` (relative path -> bytes and modification time), folders included.
fn snapshot(dir: &Path) -> std::collections::BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
    fn walk(
        root: &Path,
        dir: &Path,
        out: &mut std::collections::BTreeMap<String, (Vec<u8>, std::time::SystemTime)>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            // Read from the file itself: a listing's times can lag on Windows (NTFS updates the
            // copy in the parent's index lazily).
            let meta = std::fs::metadata(&path).unwrap();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if meta.is_dir() {
                out.insert(format!("{rel}/"), (Vec::new(), meta.modified().unwrap()));
                walk(root, &path, out);
            } else {
                out.insert(
                    rel,
                    (std::fs::read(&path).unwrap(), meta.modified().unwrap()),
                );
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn index_rows(dir: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open_with_flags(
        dir.join("cards.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut stmt = conn.prepare("SELECT id FROM cards ORDER BY id").unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Review R1 P1-1 (decision 1 as the coordinator resolved it): a read-only open writes nothing at
/// all in the data folder: not the index (bytes, time, rows), not its epoch, not a lock file, not
/// threads/, not a thread. Covered with the index present, missing (rows built in memory) and
/// with no threads/ folder at all. At 682014fef59 the open created threads/ and the lock, set the
/// index epoch and recreated a missing index.
#[test]
fn a_read_only_open_writes_nothing_in_the_data_folder() {
    for case in ["index", "no index", "empty folder"] {
        let dir = tempfile::tempdir().unwrap();
        if case != "empty folder" {
            let (store, _) = open(dir.path());
            store
                .create_thread(Some(tid("active")), created("active", "/w"))
                .unwrap();
            store
                .append(
                    &tid("active"),
                    vec![input("i1", "go"), started("r1", &["i1"])],
                )
                .unwrap();
            store
                .create_thread(Some(tid("torn")), created("torn", "/w"))
                .unwrap();
            store
                .append(&tid("torn"), vec![input("j1", "one")])
                .unwrap();
            store.flush().unwrap();
            drop(store);
            append_raw(dir.path(), "torn", br#"{"seq":3,"at":"#);
        }
        if case == "no index" {
            for name in ["cards.sqlite", "cards.sqlite-wal", "cards.sqlite-shm"] {
                let _ = std::fs::remove_file(dir.path().join(name));
            }
        }
        // The rows are read (by SQLite, which may touch -wal/-shm) before the snapshot and again
        // only after the comparison.
        let rows = (case == "index").then(|| index_rows(dir.path()));
        // Times move on a write even when bytes do not.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let before = snapshot(dir.path());
        let (store, _) = Store::open(
            dir.path(),
            StoreOptions {
                faults: Faults {
                    fake_unsupported_volume: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .expect("a read-only store opens");
        if case != "empty folder" {
            assert!(store.card(&tid("active")).unwrap().is_some(), "{case}");
            let _ = store.read(&tid("torn"), None);
            assert!(store.append(&tid("torn"), vec![renamed("x")]).is_err());
        }
        let _ = store.flush();
        store.close().unwrap();
        let after = snapshot(dir.path());
        let changed: Vec<&String> = before
            .keys()
            .chain(after.keys())
            .filter(|k| before.get(*k) != after.get(*k))
            .collect();
        assert!(
            changed.is_empty(),
            "{case}: the data folder changed: {changed:?}"
        );
        if let Some(rows) = rows {
            assert_eq!(index_rows(dir.path()), rows, "{case}");
        }
    }
}

/// Review R1 P1-3: on a writable store a log whose identity cannot be read drives no index row (a
/// rebuild leaves the folder unindexed instead). At 682014fef59 the rebuild wrote its row.
#[test]
fn a_rebuild_writes_no_row_for_a_log_whose_identity_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        store.append(&tid("t"), vec![input("i1", "one")]).unwrap();
    }
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let card_before = std::fs::read(thread_dir(dir.path(), "t").join("card.json")).unwrap();
    let (store, report) = Store::open(
        dir.path(),
        StoreOptions {
            faults: Faults {
                fail_file_id: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("the store opens");
    assert_eq!(report.unindexed.len(), 1, "{:?}", report.unindexed);
    drop(store);
    assert!(index_rows(dir.path()).is_empty(), "a row was written");
    assert_eq!(
        std::fs::read(thread_dir(dir.path(), "t").join("card.json")).unwrap(),
        card_before
    );
    // Readable again: the next start indexes it.
    let (store, _) = open(dir.path());
    assert!(store.card(&tid("t")).unwrap().is_some());
}

/// Review R1 P1-4: whether an unfinished create committed is decided only from a handle whose
/// identity was read; without one the folder and the creation intent stay. At 682014fef59 the
/// create was abandoned (folder and row removed) from an unchecked read.
#[test]
fn an_unfinished_create_is_kept_when_its_logs_identity_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        let _ = testing::create_thread_stopping_after(&store, tid("t"), created("t", "/w"), 3);
        testing::crash(store);
    }
    assert!(log_path(dir.path(), "t").exists());
    let (store, report) = Store::open(
        dir.path(),
        StoreOptions {
            faults: Faults {
                fail_file_id: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("the store opens");
    assert!(
        report.abandoned_creates.is_empty(),
        "{:?}",
        report.abandoned_creates
    );
    drop(store);
    assert!(log_path(dir.path(), "t").exists(), "the folder was removed");
    assert_eq!(index_rows(dir.path()), vec!["t".to_string()]);
    let (_store, report) = open(dir.path());
    assert_eq!(report.abandoned_creates, vec!["t".to_string()]);
}

/// Review R2 P1-3: a read-only open never opens cards.sqlite (another process may be writing it;
/// an immutable read would not see that). The rows come from the thread folders, so an index row
/// whose folder is gone is not served. At a1881959aa6 a complete index was read (immutable) and the
/// row was served.
#[test]
fn a_read_only_open_builds_rows_from_the_folders_and_never_reads_the_index() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        for name in ["kept", "gone"] {
            store
                .create_thread(Some(tid(name)), created(name, "/w"))
                .unwrap();
        }
        store.flush().unwrap();
        store.close().unwrap();
    }
    // The folder goes behind the index's back; the index still holds its row.
    std::fs::remove_dir_all(thread_dir(dir.path(), "gone")).unwrap();
    assert_eq!(
        index_rows(dir.path()),
        vec!["gone".to_string(), "kept".to_string()]
    );
    let (store, report) = Store::open(
        dir.path(),
        StoreOptions {
            faults: Faults {
                fake_unsupported_volume: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("a read-only store opens");
    assert!(store.card(&tid("kept")).unwrap().is_some());
    let gone = store.card(&tid("gone"));
    assert!(
        matches!(gone, Ok(None)),
        "a row read from cards.sqlite was served: {gone:?}"
    );
    let reason = serde_json::to_string(&report.index).unwrap();
    assert!(reason.contains("cards.sqlite is not opened"), "{reason}");
}
