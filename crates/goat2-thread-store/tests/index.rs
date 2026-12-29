mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{CardFilter, CardUpdate, IndexOutcome, StoreError, testing};

fn populate(store: &goat2_thread_store::Store, n: usize) {
    for i in 0..n {
        let id = format!("t{i}");
        let mut c = created(&id, if i % 2 == 0 { "/even" } else { "/odd" });
        if i == 0 {
            c.bot_id = Some(BotId::new("bot-1"));
            c.kind = ThreadKind::Bot;
        }
        store.create_thread(Some(tid(&id)), c).unwrap();
        store.append(&tid(&id), full_run("r1", "i1", &id)).unwrap();
    }
}

#[test]
fn deleting_the_index_rebuilds_it_from_the_folders() {
    let dir = tempfile::tempdir().unwrap();
    let before: Vec<ThreadCard> = {
        let (store, _) = open(dir.path());
        populate(&store, 5);
        store.find(&CardFilter::default())
    };
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, report) = open(dir.path());
    assert!(matches!(&report.index, IndexOutcome::Rebuilt { reason, .. } if reason == "missing"));
    assert_eq!(report.threads, 5);
    assert_eq!(report.logs_opened, 5, "rebuild verifies every log's tail");
    for card in before {
        assert!(same_card(&store.card(&card.id).unwrap().unwrap(), &card));
    }
}

#[test]
fn a_garbage_index_file_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        populate(&store, 2);
    }
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.path().join(format!("cards.sqlite{suffix}")));
    }
    std::fs::write(dir.path().join("cards.sqlite"), vec![0x5a; 8192]).unwrap();
    let (_store, report) = open(dir.path());
    assert!(
        matches!(&report.index, IndexOutcome::Rebuilt { reason, .. } if reason.starts_with("corrupt")),
        "{:?}",
        report.index
    );
    assert_eq!(report.threads, 2);
}

#[test]
fn find_uses_only_index_fields() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    populate(&store, 4);
    store
        .create_thread(Some(tid("kid")), child_created("kid", "t1"))
        .unwrap();
    store
        .append(
            &tid("t3"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some("2026-11-28T10:00:00Z".into())),
                ..Default::default()
            }))],
        )
        .unwrap();
    store
        .append(&tid("t2"), vec![input("q", "queued")])
        .unwrap();
    let ids = |f: CardFilter| {
        let mut v: Vec<String> = store
            .find(&f)
            .into_iter()
            .map(|c| c.id.to_string())
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        ids(CardFilter {
            cwd: Some("/even".into()),
            ..Default::default()
        }),
        vec!["t0", "t2"]
    );
    assert_eq!(
        ids(CardFilter {
            parent_thread_id: Some(tid("t1")),
            ..Default::default()
        }),
        vec!["kid"]
    );
    assert_eq!(
        ids(CardFilter {
            status: Some(ThreadStatus::Queued),
            ..Default::default()
        }),
        vec!["t2"]
    );
    assert_eq!(
        ids(CardFilter {
            kind: Some(ThreadKind::Bot),
            ..Default::default()
        }),
        vec!["t0"]
    );
    assert_eq!(
        ids(CardFilter {
            bot_id: Some(BotId::new("bot-1")),
            ..Default::default()
        }),
        vec!["t0"]
    );
    assert_eq!(
        ids(CardFilter {
            archived: Some(true),
            ..Default::default()
        }),
        vec!["t3"]
    );
    assert_eq!(
        ids(CardFilter {
            project_id: Some(ProjectId::new("proj-1")),
            ..Default::default()
        })
        .len(),
        5
    );
}

#[test]
fn cards_after_returns_changes_and_resets() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    populate(&store, 3);
    let first = store.cards_after(None);
    assert_eq!(first.cards.len(), 3);
    assert!(first.reset.is_none());
    let (_, rx) = store.subscribe_cards(Some(&first.cursor));
    store.append(&tid("t1"), vec![renamed("changed")]).unwrap();
    let changed = store.cards_after(Some(&first.cursor));
    assert_eq!(
        changed
            .cards
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        vec!["t1"]
    );
    store.delete_thread(&tid("t2")).unwrap();
    // A cursor from before a deletion resets (docs/structure/30_wire.md: no tombstones in Part 1).
    let next = store.cards_after(Some(&first.cursor));
    assert_eq!(next.reset, Some(ResetReason::ThreadMissing));
    assert_eq!(next.cards.len(), 2);
    let updates: Vec<CardUpdate> = rx.try_iter().collect();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, CardUpdate::Changed(c) if c.id.as_str() == "t1"))
    );
    assert!(
        updates.iter().any(
            |u| matches!(u, CardUpdate::Removed { thread_id, .. } if thread_id.as_str() == "t2")
        )
    );
    let caught_up = store.cards_after(Some(&next.cursor));
    assert!(caught_up.cards.is_empty() && caught_up.reset.is_none());
    let mut future = next.cursor.clone();
    future.card_seq += 10;
    assert_eq!(
        store.cards_after(Some(&future)).reset,
        Some(ResetReason::InvalidCursor)
    );
    drop(store);
    let (store, _) = open(dir.path());
    let after_restart = store.cards_after(Some(&next.cursor));
    assert_eq!(after_restart.reset, Some(ResetReason::EpochChanged));
    assert_eq!(after_restart.cards.len(), 2);
}

#[test]
fn a_clean_start_opens_no_logs_and_a_crash_opens_only_dirty_or_active_ones() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        populate(&store, 10);
        for id in ["t3", "t7"] {
            store
                .append(
                    &tid(id),
                    vec![input("i9", "x"), started("r9", &["i9"]), accepted("r9")],
                )
                .unwrap();
        }
        // Batched in-run writes are flushed: rows are clean but still mark the active run.
        store.flush().unwrap();
        testing::crash(store);
    }
    let (store, report) = open(dir.path());
    assert_eq!(report.logs_opened, 2);
    let mut settled: Vec<_> = report
        .settled
        .iter()
        .map(|s| (s.thread_id.clone(), s.outcome.clone()))
        .collect();
    settled.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        settled,
        vec![
            ("t3".to_string(), RunOutcome::Interrupted),
            ("t7".to_string(), RunOutcome::Interrupted)
        ]
    );
    drop(store);
    let (_, report) = open(dir.path());
    assert_eq!(report.logs_opened, 0);
    assert!(report.settled.is_empty());
}

#[test]
fn a_crash_inside_delete_does_not_bring_the_thread_back() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        populate(&store, 2);
        testing::delete_thread_stopping_after_rename(&store, &tid("t1")).unwrap();
        testing::crash(store);
    }
    {
        let (store, report) = open(dir.path());
        assert_eq!(report.removed_deleted, vec!["t1"]);
        assert!(store.card(&tid("t1")).unwrap().is_none());
    }
    // Same crash, then the index is lost: the rebuild skips and removes the trash folder.
    {
        let (store, _) = open(dir.path());
        testing::delete_thread_stopping_after_rename(&store, &tid("t0")).unwrap();
        testing::crash(store);
    }
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, report) = open(dir.path());
    assert_eq!(report.threads, 0);
    assert!(store.card(&tid("t0")).unwrap().is_none());
    let names: Vec<String> = std::fs::read_dir(dir.path().join("threads"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.is_empty(), "{names:?}");
}

#[test]
fn a_second_store_on_the_same_directory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_store, _) = open(dir.path());
    assert!(matches!(
        goat2_thread_store::Store::open(dir.path(), Default::default()),
        Err(StoreError::Locked)
    ));
}

#[test]
fn a_lock_held_for_a_moment_does_not_refuse_the_open() {
    // goat2_search, macbookpro2: a child spawned between fork and exec briefly shares the open
    // store.lock description (O_CLOEXEC closes it only at exec), so a store dropped and reopened
    // in the same process was refused with Locked about 7% of the time. A lock that goes away
    // within the wait is not a second holder: open waits for it instead of failing.
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.path().join("store.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(lock);
    });
    let opened = goat2_thread_store::Store::open(dir.path(), Default::default());
    releaser.join().unwrap();
    assert!(opened.is_ok(), "{:?}", opened.err());
}

#[cfg(unix)]
#[test]
fn reopening_a_dropped_store_is_not_refused_while_children_are_spawned() {
    // The real cause behind the test above: another thread spawning processes in a loop.
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let spawner = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::process::Command::new("/usr/bin/true").status();
            }
        })
    };
    let mut refused = 0;
    for _ in 0..100 {
        match goat2_thread_store::Store::open(dir.path(), Default::default()) {
            Ok(store) => drop(store),
            Err(StoreError::Locked) => refused += 1,
            Err(e) => panic!("{e}"),
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    spawner.join().unwrap();
    assert_eq!(refused, 0);
}

/// Power loss or a short write can leave cards.sqlite cut anywhere, a partial last page included.
/// SQLite reads the missing bytes as zeros, so a damaged page may decode into rows whose columns
/// have the wrong type instead of reporting SQLITE_CORRUPT. The index is a cache: every cut must
/// still open, rebuilt from the folders when needed, with every thread in it.
#[test]
fn an_index_cut_short_anywhere_still_opens_with_every_thread() {
    let template = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(template.path());
        populate(&store, 200);
    }
    let len = std::fs::metadata(template.path().join("cards.sqlite"))
        .unwrap()
        .len();
    let cuts = [
        len / 10,
        len / 2,
        len * 9 / 10,
        len * 99 / 100,
        len - 4096,
        len - 1,
    ];
    for cut in cuts {
        let dir = tempfile::tempdir().unwrap();
        copy_tree(template.path(), dir.path());
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join("cards.sqlite"))
            .unwrap();
        file.set_len(cut).unwrap();
        drop(file);
        let (store, report) = goat2_thread_store::Store::open(
            dir.path(),
            goat2_thread_store::StoreOptions::default(),
        )
        .unwrap_or_else(|e| panic!("cut at {cut} of {len}: open failed: {e:?}"));
        assert_eq!(report.threads, 200, "cut at {cut} of {len}");
        assert_eq!(
            store.find(&CardFilter::default()).len(),
            200,
            "cut at {cut} of {len}"
        );
    }
}

/// Rows whose columns decode to the wrong type (a NULL id, text in a mark column) are damage in a
/// rebuildable cache: the open rebuilds the index from the folders instead of failing.
#[test]
fn index_rows_with_the_wrong_column_types_are_rebuilt() {
    for damage in [
        "UPDATE cards SET id = NULL WHERE id = 't3'",
        "UPDATE cards SET dirty = 'x' WHERE id = 't1'",
        "UPDATE cards SET doc = x'00ff' WHERE id = 't2'",
        "UPDATE meta SET value = x'31' WHERE key = 'complete'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let before: Vec<ThreadCard> = {
            let (store, _) = open(dir.path());
            populate(&store, 5);
            store.find(&CardFilter::default())
        };
        {
            let conn = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
            assert_eq!(conn.execute(damage, []).unwrap(), 1, "{damage}");
        }
        let (store, report) = goat2_thread_store::Store::open(
            dir.path(),
            goat2_thread_store::StoreOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{damage}: open failed: {e:?}"));
        assert!(
            matches!(&report.index, IndexOutcome::Rebuilt { reason, complete: true } if reason.starts_with("corrupt")),
            "{damage}: {:?}",
            report.index
        );
        assert_eq!(report.threads, 5, "{damage}");
        for card in before {
            assert!(
                same_card(&store.card(&card.id).unwrap().unwrap(), &card),
                "{damage}"
            );
        }
        assert!(
            dir.path().join("cards.sqlite.pre-rebuild.bak").is_file(),
            "{damage}: expected pre-rebuild safety backup of cards.sqlite"
        );
    }
}

#[test]
fn schema_mismatch_captures_pre_rebuild_safety_backup_before_recreating_index() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        populate(&store, 3);
    }
    let db_path = dir.path().join("cards.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA user_version = 99;").unwrap();
    }

    let (store, report) =
        goat2_thread_store::Store::open(dir.path(), goat2_thread_store::StoreOptions::default())
            .unwrap();
    assert!(matches!(
        report.index,
        IndexOutcome::Rebuilt { complete: true, .. }
    ));
    assert_eq!(store.find(&CardFilter::default()).len(), 3);

    let backup_path = dir.path().join("cards.sqlite.pre-rebuild.bak");
    assert!(backup_path.is_file(), "pre-rebuild backup must be created");
    let bak_conn = rusqlite::Connection::open_with_flags(
        &backup_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let version: i64 = bak_conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99);
}

#[test]
fn open_reindexing_on_mismatched_index_does_not_clobber_pre_rebuild_backup() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        populate(&store, 2);
    }
    let db_path = dir.path().join("cards.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA user_version = 77;").unwrap();
    }

    let (store, report) = goat2_thread_store::Store::open_reindexing(
        dir.path(),
        goat2_thread_store::StoreOptions::default(),
    )
    .unwrap();
    assert_eq!(store.find(&CardFilter::default()).len(), 2);
    assert!(matches!(
        report.index,
        IndexOutcome::Rebuilt { complete: true, .. }
    ));

    // Backup must still hold the original v77 database, NOT an empty recreated v1 DB.
    let backup_path = dir.path().join("cards.sqlite.pre-rebuild.bak");
    assert!(backup_path.is_file());
    let bak_conn = rusqlite::Connection::open_with_flags(
        &backup_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let version: i64 = bak_conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 77);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn power_loss_boot_id_mismatch_rebuilds_and_settles_active_run_even_if_wal_dirty_mark_rolled_back()
{
    let dir = tempfile::tempdir().unwrap();
    let tid = {
        let (store, _) = open(dir.path());
        let card = store
            .create_thread(None, created("power-loss-thread", "/work"))
            .unwrap();
        store
            .append(
                &card.id,
                vec![input("in-1", "hello"), started("run-1", &["in-1"])],
            )
            .unwrap();
        let tid = card.id.clone();
        testing::crash(store);
        tid
    };

    // Simulate OS power loss where unsynced `synchronous=NORMAL` WAL marks rolled back
    // (`dirty = 0, active_run = 0`) while `unclean_boot_id` still names the previous OS boot.
    {
        let conn = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        conn.execute(
            "UPDATE cards SET dirty = 0, active_run = 0 WHERE id = ?1",
            [tid.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('unclean_boot_id', 'prior-boot-before-power-loss')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )
        .unwrap();
    }

    let (store, report) = open(dir.path());
    assert!(
        matches!(report.index, IndexOutcome::Rebuilt { complete: true, .. }),
        "unclean boot ID mismatch must trigger full rebuild from canonical goat.jsonl: {:?}",
        report.index
    );
    assert!(
        report
            .settled
            .iter()
            .any(|s| s.thread_id == tid.as_str() && s.run_id == "run-1"),
        "active run from canonical goat.jsonl must be settled after power-loss rebuild: {:?}",
        report.settled
    );
    let card = store.card(&tid).unwrap().expect("rebuilt card present");
    assert_eq!(card.id, tid);
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let to = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&to).unwrap();
            copy_tree(&entry.path(), &to);
        } else if entry.file_name() != "store.lock" {
            std::fs::copy(entry.path(), &to).unwrap();
        }
    }
}
