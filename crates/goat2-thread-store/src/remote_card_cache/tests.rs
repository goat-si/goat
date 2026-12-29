use std::path::PathBuf;
use std::sync::{Arc, Barrier};

use crate::contract::{Epoch, ThreadStatus};
use crate::test_common as common;

use super::sql::{save_cursor, write_card};
use super::*;

const AT: &str = "2026-12-08T00:00:00Z";

fn open() -> (tempfile::TempDir, RemoteCardCache) {
    let dir = tempfile::tempdir().unwrap();
    let cache = RemoteCardCache::open(dir.path().join("remote.sqlite")).unwrap();
    (dir, cache)
}

fn card(id: &str, seq: u64, status: ThreadStatus, at: &str) -> ThreadCard {
    let (mut card, _) = crate::fold::initial(
        &id.into(),
        &common::created(id, "/work"),
        &Epoch::new("thread-epoch"),
        seq,
        at,
    );
    card.card_seq = seq;
    card.status = status;
    card
}

fn idle(id: &str, seq: u64) -> ThreadCard {
    card(id, seq, ThreadStatus::Idle, AT)
}

fn all(cache: &RemoteCardCache) -> Vec<ThreadCard> {
    cache
        .query_page(RemoteCardFilter::default(), None, 10_000)
        .unwrap()
        .rows
        .into_iter()
        .map(|row| row.card)
        .collect()
}

#[test]
fn machine_inventory_and_cards_survive_reopen() {
    let (dir, mut cache) = open();
    let cards = [idle("later", 7), idle("earlier", 2)];
    cache
        .atomic_replace_machine_with_generation("b", "epoch", "epoch", 8, &cards)
        .unwrap();
    cache
        .atomic_replace_machine_with_generation("a", "epoch", "epoch", 0, &[])
        .unwrap();
    drop(cache);
    let cache = RemoteCardCache::open(dir.path().join("remote.sqlite")).unwrap();
    let machines = cache.list_machines().unwrap();
    assert_eq!(
        machines
            .iter()
            .map(|m| m.node_id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(machines[1].cursor.remote_seq, 8);
    assert_eq!(
        cache.load_machine_cards("b").unwrap(),
        [idle("earlier", 2), idle("later", 7)]
    );
    assert!(cache.load_machine_cards("a").unwrap().is_empty());
}

#[test]
fn detach_and_resume_a_thousand_times_loses_no_completed_cards() {
    let (dir, mut cache) = open();
    let cards: Vec<_> = (0..32)
        .map(|i| idle(&format!("thread-{i:02}"), i))
        .collect();
    cache
        .upsert_cards("machine", "generation", "epoch", 32, &cards)
        .unwrap();
    for at_ms in 1..=1000 {
        let before = cache.load_machine_cursor("machine").unwrap().unwrap();
        cache.mark_detached("machine", at_ms).unwrap();
        if at_ms == 500 {
            drop(cache);
            cache = RemoteCardCache::open(dir.path().join("remote.sqlite")).unwrap();
        }
        assert_eq!(
            cache.load_machine_cursor("machine").unwrap(),
            Some(SavedRemoteCursor {
                detached: true,
                detached_at_ms: Some(at_ms),
                ..before.clone()
            })
        );
        assert_eq!(all(&cache), cards);
        cache
            .upsert_cards(
                "machine",
                before.generation.as_deref().unwrap(),
                &before.remote_epoch,
                before.remote_seq,
                &[],
            )
            .unwrap();
        let resumed = cache.load_machine_cursor("machine").unwrap().unwrap();
        assert!(!resumed.detached);
        assert_eq!(resumed.detached_at_ms, None);
        assert_eq!(resumed.local_seq, before.local_seq);
    }
    assert_eq!(all(&cache), cards);
}

#[test]
fn delta_guards_sequences_removals_and_cursor() {
    let (_dir, mut cache) = open();
    let newer = idle("thread", 8);
    cache
        .upsert_cards("n", "g", "e", 9, std::slice::from_ref(&newer))
        .unwrap();
    cache
        .apply_delta(
            "n",
            "g",
            "e",
            10,
            &[idle("thread", 7)],
            &[("thread".into(), 7)],
        )
        .unwrap();
    assert_eq!(all(&cache), std::slice::from_ref(&newer));

    let mut refreshed = newer;
    refreshed.title = "same sequence refresh".into();
    cache
        .upsert_cards("n", "g", "e", 10, std::slice::from_ref(&refreshed))
        .unwrap();
    assert_eq!(all(&cache), [refreshed]);
    let before = cache.load_machine_cursor("n").unwrap();
    assert!(matches!(
        cache.upsert_cards("n", "g", "e", 9, &[]),
        Err(CacheError::StaleFrame)
    ));
    assert!(matches!(
        cache.upsert_cards("n", "g", "e2", 10, &[]),
        Err(CacheError::SnapshotRequired)
    ));
    assert!(matches!(
        cache.upsert_cards("n", "g2", "e", 10, &[]),
        Err(CacheError::SnapshotRequired)
    ));
    assert!(matches!(
        cache.upsert_cards("n", "g", "e", 10, &[idle("ahead", 11)]),
        Err(CacheError::ChangeAheadOfCursor)
    ));
    assert_eq!(cache.load_machine_cursor("n").unwrap(), before);

    cache
        .apply_delta(
            "n",
            "g",
            "e",
            12,
            &[idle("thread", 12)],
            &[("thread".into(), 12)],
        )
        .unwrap();
    assert!(all(&cache).is_empty());
    cache
        .upsert_cards("n", "g", "e", 12, &[idle("thread", 12)])
        .unwrap();
    assert!(all(&cache).is_empty());
    cache
        .upsert_cards("n", "g", "e", 13, &[idle("thread", 13)])
        .unwrap();
    assert_eq!(all(&cache), [idle("thread", 13)]);
}

#[test]
fn tombstones_are_bounded_and_pruned_replays_require_a_snapshot() {
    let (dir, mut cache) = open();
    cache
        .upsert_cards("n", "g", "e", 1, &[idle("trash-00000", 1)])
        .unwrap();
    let removals: Vec<_> = (0..MAX_TOMBSTONES_PER_MACHINE + 3)
        .map(|i| (ThreadId(format!("trash-{i:05}")), (i + 2) as u64))
        .collect();
    cache.apply_tombstones("n", &removals).unwrap();
    assert_eq!(
        cache.load_machine_cursor("n").unwrap().unwrap().remote_seq,
        1
    );
    assert_eq!(
        cache
            .conn
            .query_row("SELECT count(*) FROM remote_tombstones", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        MAX_TOMBSTONES_PER_MACHINE
    );
    drop(cache);
    let mut cache = RemoteCardCache::open(dir.path().join("remote.sqlite")).unwrap();
    let seq = removals.last().unwrap().1;
    assert!(matches!(
        cache.upsert_cards("n", "g", "e", seq, &[idle("trash-00000", 2)]),
        Err(CacheError::SnapshotRequired)
    ));
    assert!(all(&cache).is_empty());
    let survivor = idle("still-live", 1);
    assert_eq!(
        cache
            .atomic_replace_machine("n", "e", seq, std::slice::from_ref(&survivor))
            .unwrap()
            .upserted,
        std::slice::from_ref(&survivor)
    );
    assert_eq!(all(&cache), [survivor]);
}

#[test]
fn snapshot_replacement_has_an_exact_diff_and_wal_readers_never_see_a_gap() {
    let (dir, mut reader) = open();
    let path = dir.path().join("remote.sqlite");
    let same = idle("same", 1);
    let originals = [idle("change", 5), idle("remove", 5), same.clone()];
    reader.upsert_cards("n", "g", "e", 5, &originals).unwrap();
    reader
        .apply_tombstones("n", &[("return".into(), 5)])
        .unwrap();
    let changed = idle("change", 2);
    let returned = idle("return", 3);
    let snapshot = [returned.clone(), same.clone(), changed.clone()];
    let mut writer = RemoteCardCache::open(&path).unwrap();
    let held = reader.conn.transaction().unwrap();
    let count = |conn: &Connection| -> i64 {
        conn.query_row("SELECT count(*) FROM remote_cards", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(count(&held), 3);
    let before = load_cursor(&held, "n").unwrap().unwrap();
    let diff = std::thread::spawn(move || {
        writer
            .atomic_replace_machine("n", "e2", 3, &snapshot)
            .unwrap()
    })
    .join()
    .unwrap();
    assert_eq!(
        diff,
        ReplaceDiff {
            upserted: vec![changed.clone(), returned.clone()],
            removed: vec!["remove".into()],
        }
    );
    assert_eq!(count(&held), 3);
    assert_eq!(load_cursor(&held, "n").unwrap(), Some(before.clone()));
    assert_eq!(
        held.query_row(
            "SELECT card_seq FROM remote_cards WHERE thread_id='change'",
            [],
            |row| read_seq(row, 0)
        )
        .unwrap(),
        5
    );
    held.commit().unwrap();
    assert_eq!(
        all(&reader),
        [changed.clone(), returned.clone(), same.clone()]
    );
    let after = reader.load_machine_cursor("n").unwrap().unwrap();
    assert_eq!(
        (
            after.generation.as_deref(),
            after.remote_epoch.as_str(),
            after.remote_seq,
            after.local_seq
        ),
        (Some("g"), "e2", 3, before.local_seq + 1)
    );
    assert_eq!(
        reader
            .atomic_replace_machine("n", "e2", 3, &[same, returned, changed])
            .unwrap(),
        ReplaceDiff::default()
    );
}

#[test]
fn snapshot_binds_generation_and_fences_late_cards_missing_from_snapshot() {
    let (_dir, mut cache) = open();
    cache
        .atomic_replace_machine("n", "e", 3, &[idle("known", 1)])
        .unwrap();
    assert_eq!(
        cache.load_machine_cursor("n").unwrap().unwrap().generation,
        None
    );
    cache.upsert_cards("n", "g1", "e", 3, &[]).unwrap();
    assert!(matches!(
        cache.upsert_cards("n", "g1", "e", 3, &[idle("missing", 2)]),
        Err(CacheError::SnapshotRequired)
    ));
    assert_eq!(all(&cache), [idle("known", 1)]);
    cache
        .atomic_replace_machine_with_generation("n", "g2", "e", 1, &[idle("new", 1)])
        .unwrap();
    assert!(matches!(
        cache.upsert_cards("n", "g1", "e", 3, &[]),
        Err(CacheError::SnapshotRequired)
    ));
    assert_eq!(all(&cache), [idle("new", 1)]);
}

#[test]
fn invalid_snapshot_or_delta_leaves_every_table_unchanged() {
    let (_dir, mut cache) = open();
    cache
        .upsert_cards("n", "g", "e", 5, &[idle("existing", 5)])
        .unwrap();
    let before = cache.load_machine_cursor("n").unwrap();
    assert!(matches!(
        cache.atomic_replace_machine("n", "new", 3, &[idle("dupe", 1), idle("dupe", 2)]),
        Err(CacheError::DuplicateThread(_))
    ));
    let broken = card("z-broken", 2, ThreadStatus::Idle, "bad timestamp");
    assert!(matches!(
        cache.atomic_replace_machine("n", "new", 3, &[idle("a-valid", 1), broken.clone()]),
        Err(CacheError::InvalidTimestamp(_))
    ));
    assert!(matches!(
        cache.apply_delta(
            "n",
            "g",
            "e",
            6,
            &[idle("a-valid", 1), broken],
            &[("existing".into(), 6)]
        ),
        Err(CacheError::InvalidTimestamp(_))
    ));
    assert_eq!(all(&cache), [idle("existing", 5)]);
    assert_eq!(cache.load_machine_cursor("n").unwrap(), before);
    assert_eq!(
        cache
            .conn
            .query_row("SELECT count(*) FROM remote_tombstones", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn concurrent_writers_cannot_regress_the_saved_cursor() {
    let (dir, mut cache) = open();
    let path = dir.path().join("remote.sqlite");
    cache.upsert_cards("n", "g", "e", 0, &[]).unwrap();
    let barrier = Arc::new(Barrier::new(3));
    std::thread::scope(|scope| {
        let start = |seq| {
            let mut writer = RemoteCardCache::open(&path).unwrap();
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                barrier.wait();
                writer.upsert_cards("n", "g", "e", seq, &[idle("same", seq)])
            })
        };
        let older = start(4);
        let newer = start(6);
        barrier.wait();
        assert!(matches!(
            older.join().unwrap(),
            Ok(()) | Err(CacheError::StaleFrame)
        ));
        newer.join().unwrap().unwrap();
    });
    assert_eq!(
        cache.load_machine_cursor("n").unwrap().unwrap().remote_seq,
        6
    );
    assert_eq!(all(&cache), [idle("same", 6)]);
}

#[test]
fn pages_match_the_total_order_for_all_scopes_with_large_ties() {
    let (_dir, mut cache) = open();
    let statuses = [
        ThreadStatus::Idle,
        ThreadStatus::NeedsYou,
        ThreadStatus::Queued,
        ThreadStatus::Failed,
        ThreadStatus::Running,
        ThreadStatus::Unknown("future".into()),
    ];
    let mut expected = Vec::new();
    for node in ["n3", "n1", "n2"] {
        let cards: Vec<_> = (0..800)
            .rev()
            .map(|i| {
                card(
                    &format!("t{i:04}"),
                    i as u64,
                    statuses[i % statuses.len()].clone(),
                    if i % 30 == 0 {
                        "2026-12-08T00:00:01Z"
                    } else {
                        AT
                    },
                )
            })
            .collect();
        expected.extend(cards.iter().cloned().map(|card| (node.to_string(), card)));
        cache.upsert_cards(node, "g", "e", 800, &cards).unwrap();
    }
    expected.sort_by(|(a, left), (b, right)| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| a.cmp(b))
            .then_with(|| left.id.cmp(&right.id))
    });
    for node_id in [None, Some("n2")] {
        for status in [
            RemoteCardStatus::All,
            RemoteCardStatus::Active,
            RemoteCardStatus::Completed,
        ] {
            let filter = RemoteCardFilter { node_id, status };
            let mut cursor = None;
            let mut actual = Vec::new();
            loop {
                let page = cache.query_page(filter, cursor, 31).unwrap();
                assert!(!page.rows.is_empty());
                actual.extend(page.rows.into_iter().map(|row| (row.node_id, row.card)));
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            let wanted: Vec<_> = expected
                .iter()
                .filter(|(node, card)| {
                    node_id.is_none_or(|id| id == node)
                        && match status {
                            RemoteCardStatus::All => true,
                            RemoteCardStatus::Active => matches!(
                                card.status,
                                ThreadStatus::Running | ThreadStatus::NeedsYou
                            ),
                            RemoteCardStatus::Completed => {
                                matches!(card.status, ThreadStatus::Idle | ThreadStatus::Failed)
                            }
                        }
                })
                .cloned()
                .collect();
            assert_eq!(actual, wanted);
        }
    }
    let filter = RemoteCardFilter {
        node_id: Some("n2"),
        status: RemoteCardStatus::All,
    };
    assert_eq!(
        cache.query_page(filter, None, 0).unwrap(),
        RemoteCardPage::default()
    );
    assert!(
        cache
            .query_page(filter, None, 800)
            .unwrap()
            .next_cursor
            .is_none()
    );
}

#[test]
fn eviction_trims_oldest_completed_cards_only_and_preserves_cursor() {
    let (_dir, mut cache) = open();
    let mut pinned = idle("pinned", 1);
    pinned.pinned_at = Some(AT.into());
    let newer = card("newer", 2, ThreadStatus::Idle, "2026-12-08T00:00:01Z");
    let cards = [
        pinned,
        newer,
        idle("older", 3),
        card("failed", 4, ThreadStatus::Failed, AT),
        card("running", 5, ThreadStatus::Running, AT),
        card("ask", 6, ThreadStatus::NeedsYou, AT),
        card("queued", 7, ThreadStatus::Queued, AT),
    ];
    cache.upsert_cards("n", "g", "e", 7, &cards).unwrap();
    cache
        .upsert_cards("other", "g", "e", 1, &[idle("other", 1)])
        .unwrap();
    assert_eq!(cache.evict_lru_cards("n", 6).unwrap(), 1);
    assert!(!all(&cache).iter().any(|card| card.id.as_str() == "older"));
    assert_eq!(cache.evict_lru_cards("n", 0).unwrap(), 2);
    let ids: Vec<_> = all(&cache).into_iter().map(|card| card.id.0).collect();
    assert_eq!(ids, ["ask", "pinned", "queued", "running", "other"]);
    assert_eq!(cache.evict_lru_cards("n", 0).unwrap(), 0);
    let cursor = cache.load_machine_cursor("n").unwrap().unwrap();
    assert_eq!((cursor.remote_seq, cursor.local_seq), (7, 3));
}

#[test]
fn purge_deletes_only_the_forgotten_machines_rows() {
    let (dir, mut cache) = open();
    for node in ["keep", "forget"] {
        cache
            .upsert_cards(node, "g", "e", 2, &[idle("same", 1)])
            .unwrap();
        cache.apply_tombstones(node, &[("gone".into(), 2)]).unwrap();
    }
    cache.mark_detached("forget", 100).unwrap();
    cache.purge_machine("forget").unwrap();
    cache.purge_machine("forget").unwrap();
    drop(cache);
    let cache = RemoteCardCache::open(dir.path().join("remote.sqlite")).unwrap();
    assert!(cache.load_machine_cursor("forget").unwrap().is_none());
    assert!(cache.load_machine_cursor("keep").unwrap().is_some());
    assert_eq!(all(&cache), [idle("same", 1)]);
    assert_eq!(
        cache
            .conn
            .query_row("SELECT node_id FROM remote_tombstones", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "keep"
    );
}

#[test]
fn schema_migration_is_atomic_and_future_versions_are_refused() {
    let (dir, cache) = open();
    let path = dir.path().join("remote.sqlite");
    assert_eq!(schema_version(&cache.conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        cache
            .conn
            .pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    assert_eq!(
        cache
            .conn
            .pragma_query_value(None, "busy_timeout", |row| row.get::<_, i64>(0))
            .unwrap(),
        5000
    );
    cache
        .conn
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(cache);
    assert!(matches!(
        RemoteCardCache::open(&path),
        Err(CacheError::SchemaVersion(2))
    ));
    let failed = dir.path().join("migration-failure.sqlite");
    let conn = Connection::open(&failed).unwrap();
    conn.execute("CREATE TABLE remote_tombstones(marker TEXT)", [])
        .unwrap();
    conn.execute("INSERT INTO remote_tombstones VALUES ('existing')", [])
        .unwrap();
    assert!(matches!(
        RemoteCardCache::open(&failed),
        Err(CacheError::Sqlite(_))
    ));
    assert_eq!(schema_version(&conn).unwrap(), 0);
    assert_eq!(
        conn.query_row("SELECT marker FROM remote_tombstones", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "existing"
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('remote_machines', 'remote_cards')",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn cold_start_recovers_wal_after_abrupt_writer_exit() {
    const CHILD_DB: &str = "REMOTE_CARD_CACHE_CRASH_TEST_DB";
    if let Some(path) = std::env::var_os(CHILD_DB).map(PathBuf::from) {
        let mut cache = RemoteCardCache::open(&path).unwrap();
        cache
            .conn
            .pragma_update(None, "wal_autocheckpoint", 0)
            .unwrap();
        cache
            .upsert_cards("n", "g", "e", 2, &[idle("committed", 2)])
            .unwrap();
        cache.conn.pragma_update(None, "cache_size", 8).unwrap();
        let tx = cache.conn.transaction().unwrap();
        tx.execute("DELETE FROM remote_cards", []).unwrap();
        save_cursor(&tx, "n", Some("g"), "uncommitted", 0, 1).unwrap();
        // Overflow SQLite's page cache so recovery has both committed and uncommitted WAL frames.
        for i in 0..128 {
            write_card(
                &tx,
                "n",
                &idle(&format!("scratch-{i}"), 0),
                &"x".repeat(4096),
            )
            .unwrap();
        }
        std::process::exit(91);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("remote.sqlite");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env(CHILD_DB, &path)
        .args([
            "--exact",
            "remote_card_cache::tests::cold_start_recovers_wal_after_abrupt_writer_exit",
        ])
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(91),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        dir.path()
            .join("remote.sqlite-wal")
            .metadata()
            .unwrap()
            .len()
            > 128 * 1024
    );
    let cache = RemoteCardCache::open(path).unwrap();
    assert_eq!(all(&cache), [idle("committed", 2)]);
    let cursor = cache.load_machine_cursor("n").unwrap().unwrap();
    assert_eq!((cursor.remote_epoch.as_str(), cursor.remote_seq), ("e", 2));
}

#[test]
fn evict_lru_cards_preserves_idle_card_with_needs_you_or_open_resends() {
    let (_dir, mut cache) = open();
    let mut needs_card = card("needs-old", 1, ThreadStatus::Idle, "2026-01-01T00:00:00Z");
    needs_card.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Approval,
        summary: "approve".into(),
        request_id: None,
    });
    let mut resend_card = card(
        "resend-old",
        2,
        ThreadStatus::Failed,
        "2026-01-02T00:00:00Z",
    );
    resend_card.open_resends = Some(1);
    let mut active_run_card = card(
        "active-run-old",
        3,
        ThreadStatus::Idle,
        "2026-01-03T00:00:00Z",
    );
    active_run_card.active_run_id = Some(goat2_contracts::RunId::new("run-42"));
    let newer_idle = card("idle-new", 4, ThreadStatus::Idle, "2026-12-01T00:00:00Z");
    cache
        .upsert_cards(
            "n",
            "g",
            "e",
            4,
            &[needs_card, resend_card, active_run_card, newer_idle],
        )
        .unwrap();
    cache.evict_lru_cards("n", 1).unwrap();
    let kept: Vec<String> = cache
        .load_machine_cards("n")
        .unwrap()
        .into_iter()
        .map(|c| c.id.0)
        .collect();
    assert!(
        kept.contains(&"needs-old".to_owned())
            && kept.contains(&"resend-old".to_owned())
            && kept.contains(&"active-run-old".to_owned()),
        "LRU eviction must never drop needs_you/open_resends/activeRunId cards: {kept:?}"
    );
    assert!(!kept.contains(&"idle-new".to_owned()));
}

#[test]
fn evict_lru_cards_enforces_hard_protected_ceiling_preferring_inbox_over_running() {
    let (_dir, mut cache) = open();
    let mut ask_old = card("ask-old", 1, ThreadStatus::NeedsYou, "2026-01-01T00:00:00Z");
    ask_old.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Approval,
        summary: "approve".into(),
        request_id: None,
    });
    let mut ask_new = card("ask-new", 2, ThreadStatus::NeedsYou, "2026-01-02T00:00:00Z");
    ask_new.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Approval,
        summary: "approve 2".into(),
        request_id: None,
    });
    let run_old = card("run-old", 3, ThreadStatus::Running, "2026-11-01T00:00:00Z");
    let run_new = card("run-new", 4, ThreadStatus::Running, "2026-12-01T00:00:00Z");
    cache
        .upsert_cards("n", "g", "e", 4, &[ask_old, ask_new, run_old, run_new])
        .unwrap();
    assert_eq!(
        cache.evict_lru_cards_with_protected_cap("n", 1, 3).unwrap(),
        1
    );
    let mut kept: Vec<String> = cache
        .load_machine_cards("n")
        .unwrap()
        .into_iter()
        .map(|c| c.id.0)
        .collect();
    kept.sort();
    assert_eq!(kept, ["ask-new", "ask-old", "run-new"]);
    assert_eq!(
        cache.evict_lru_cards_with_protected_cap("n", 1, 1).unwrap(),
        2
    );
    let kept: Vec<String> = cache
        .load_machine_cards("n")
        .unwrap()
        .into_iter()
        .map(|c| c.id.0)
        .collect();
    assert_eq!(kept, ["ask-new"]);
}

#[test]
fn evicted_omitted_count_persists_across_reopen_and_resets_on_full_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("remote-cards.sqlite");
    {
        let mut cache = RemoteCardCache::open(&db).unwrap();
        let cards = vec![
            card("t1", 1, ThreadStatus::Idle, "2026-01-01T00:00:00Z"),
            card("t2", 2, ThreadStatus::Idle, "2026-01-02T00:00:00Z"),
            card("t3", 3, ThreadStatus::Idle, "2026-01-03T00:00:00Z"),
        ];
        cache.atomic_replace_machine("n", "e1", 3, &cards).unwrap();
        assert_eq!(cache.evict_lru_cards("n", 1).unwrap(), 2);
        assert_eq!(
            cache
                .load_machine_cursor("n")
                .unwrap()
                .unwrap()
                .omitted_count,
            2
        );
    }
    // Reopen simulates Hub restart: persisted omitted_count must survive hydration.
    let mut reopened = RemoteCardCache::open(&db).unwrap();
    assert_eq!(
        reopened
            .load_machine_cursor("n")
            .unwrap()
            .unwrap()
            .omitted_count,
        2
    );
    assert_eq!(reopened.list_machines().unwrap()[0].cursor.omitted_count, 2);

    // Authoritative full snapshot resets persisted omitted_count back to 0.
    let fresh = vec![card("t3", 3, ThreadStatus::Idle, "2026-01-03T00:00:00Z")];
    reopened
        .atomic_replace_machine("n", "e2", 3, &fresh)
        .unwrap();
    assert_eq!(
        reopened
            .load_machine_cursor("n")
            .unwrap()
            .unwrap()
            .omitted_count,
        0
    );
}
