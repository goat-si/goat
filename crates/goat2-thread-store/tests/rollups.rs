//! The store's group rollups: exact through every change and across a reopen, and a first answer whose size follows
//! the active threads (docs/design/devlog/2026-12-24-million-scale-o-active-rollups.md).

mod common;

use std::collections::HashMap;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::rollups::{ReadState, is_news};
use goat2_thread_store::{Faults, Store, StoreOptions, testing};

fn child(store: &Store, id: &str, owner: &str) {
    store
        .create_thread(Some(tid(id)), child_created(id, owner))
        .unwrap();
}

fn archived(at: Option<&str>) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        archived_at: Some(at.map(str::to_owned)),
        ..Default::default()
    }))
}

/// Every group's (total, running, needs you, failed unread, unread), walked over the cards and their logs.
fn walk(store: &Store, reads: &HashMap<&str, u64>) -> HashMap<String, [u32; 5]> {
    let mut out: HashMap<String, [u32; 5]> = HashMap::new();
    for card in store.cards_after(None).cards {
        if card.archived_at.is_some() {
            continue;
        }
        let key = card.parent.as_ref().map_or("project:proj-1".into(), |p| {
            format!("thread:{}", p.thread_id.as_str())
        });
        let news = store
            .read_after(&card.id, 0)
            .unwrap()
            .iter()
            .filter(|l| is_news(l))
            .map(|l| l.seq)
            .max()
            .unwrap_or(0);
        let unread = news > reads.get(card.id.as_str()).copied().unwrap_or(0);
        let needs = card.open_asks > 0 || card.status == ThreadStatus::NeedsYou;
        let c = out.entry(key).or_default();
        c[0] += 1;
        c[1] += u32::from(!needs && card.active_run_id.is_some());
        c[2] += u32::from(needs);
        c[3] += u32::from(unread && card.status == ThreadStatus::Failed);
        c[4] += u32::from(unread);
    }
    out
}

fn kept(store: &Store) -> HashMap<String, [u32; 5]> {
    store
        .rollups()
        .rows(usize::MAX)
        .rows
        .into_iter()
        .map(|r| {
            (
                r.group_key,
                [r.total, r.running, r.needs_you, r.failed_unread, r.unread],
            )
        })
        .collect()
}

fn epoch_and_seq(store: &Store, key: &str) -> (Epoch, u64) {
    let rows = store.rollups().rows(usize::MAX);
    let row = rows.rows.iter().find(|r| r.group_key == key).unwrap();
    (rows.epoch, row.latest_seq)
}

#[test]
fn rollups_follow_create_run_ask_finish_fail_read_archive_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let mut reads: HashMap<&str, u64> = HashMap::new();
    let check = |store: &Store, reads: &HashMap<&str, u64>, at: &str| {
        assert_eq!(kept(store), walk(store, reads), "{at}");
    };
    store
        .create_thread(Some(tid("root")), created("root", "/w"))
        .unwrap();
    for id in ["a", "b", "c"] {
        child(&store, id, "root");
    }
    check(&store, &reads, "create");
    store
        .append(
            &tid("a"),
            vec![input("i", "go"), started("r", &["i"]), accepted("r")],
        )
        .unwrap();
    check(&store, &reads, "run");
    store
        .append(
            &tid("a"),
            vec![request("q", Some("r"), RequestKind::Question)],
        )
        .unwrap();
    check(&store, &reads, "ask");
    store
        .append(
            &tid("a"),
            vec![
                resolved("q", RequestOutcome::Accept),
                answer("r", "m", "done"),
                finished("r", RunOutcome::Completed),
            ],
        )
        .unwrap();
    check(&store, &reads, "finish");
    store
        .append(
            &tid("b"),
            vec![
                input("i", "go"),
                started("r", &["i"]),
                answer("r", "m", "no"),
                finished("r", RunOutcome::Failed),
            ],
        )
        .unwrap();
    check(&store, &reads, "fail");
    let head = store.card(&tid("a")).unwrap().unwrap().applied_seq;
    store.rollups().note_read(&tid("a"), head);
    reads.insert("a", head);
    check(&store, &reads, "read");
    store
        .append(&tid("b"), vec![archived(Some("2026-12-24T00:00:00Z"))])
        .unwrap();
    check(&store, &reads, "archive");
    store.append(&tid("b"), vec![archived(None)]).unwrap();
    check(&store, &reads, "unarchive");
    store.delete_thread(&tid("b")).unwrap();
    check(&store, &reads, "delete");
    store.delete_thread(&tid("root")).unwrap();
    check(&store, &reads, "owner deleted");
    let row = store.rollups().rows(10).rows;
    assert!(
        row.iter()
            .any(|r| r.group_key == "thread:root" && r.owner_missing)
    );

    store.flush().unwrap();
    drop(store);
    let (store, _) = open(dir.path());
    check(&store, &reads, "reopen");
    assert_eq!(
        store.rollups().rows(10).unread_pending,
        0,
        "no history is read twice"
    );
}

#[test]
fn an_index_from_an_older_build_is_filled_without_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    for i in 0..20 {
        child(&store, &format!("c{i}"), "root");
        store
            .append(&tid(&format!("c{i}")), full_run("r", "i", "done"))
            .unwrap();
    }
    store.flush().unwrap();
    drop(store);
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    db.execute_batch("DROP TABLE thread_marks; DROP TABLE group_rollups;")
        .unwrap();
    drop(db);
    std::fs::write(
        dir.path().join("ui-state.json"),
        r#"{"lastReadSeq":{"c0":99,"c1":1000000}}"#,
    )
    .unwrap();
    let head = |store: &Store, id: &str| store.card(&tid(id)).unwrap().unwrap().applied_seq;

    let (store, report) = open(dir.path());
    assert!(matches!(
        report.index,
        goat2_thread_store::IndexOutcome::Loaded
    ));
    assert_eq!(store.rollups().rows(10).unread_pending, 20);
    let mut found = Vec::new();
    loop {
        let step = store.rollups().resolve_unread(7);
        found.extend(step.unread);
        if step.settled == 0 {
            break;
        }
    }
    assert_eq!(found.len(), 20, "clients were shown these as read");
    assert!(!store.rollups().has_pending());
    // both marks are above the thread's own head: they belong to other threads
    assert!(head(&store, "c0") < 99);
    let rows = store.rollups().rows(10);
    assert_eq!((rows.unread_pending, rows.totals.unread), (0, 20));
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(
        store.rollups().rows(10).unread_pending,
        0,
        "the scan is kept"
    );
    assert_eq!(kept(&store), walk(&store, &HashMap::new()));
}

#[test]
fn read_marks_of_ui_state_json_count_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    child(&store, "a", "root");
    child(&store, "b", "root");
    for id in ["a", "b"] {
        store.append(&tid(id), full_run("r", "i", "done")).unwrap();
    }
    let head = store.card(&tid("a")).unwrap().unwrap().applied_seq;
    drop(store);
    std::fs::write(
        dir.path().join("ui-state.json"),
        serde_json::json!({"lastReadSeq": {"a": head}, "other": 1}).to_string(),
    )
    .unwrap();
    let (store, _) = open(dir.path());
    assert_eq!(
        store.rollups().unread_of(&[tid("a"), tid("b")]),
        vec![false, true]
    );
    assert!(store.rollups().unsynced_reads(10).is_empty());
}

#[test]
fn a_damaged_group_row_is_corrected_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    child(&store, "a", "root");
    store.flush().unwrap();
    drop(store);
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    assert_eq!(
        db.execute("UPDATE group_rollups SET total = 40, unread = 9", [])
            .unwrap(),
        1
    );
    db.execute(
        "INSERT INTO group_rollups VALUES ('thread:gone', 3, 0, 0, 0, 0, NULL, 1)",
        [],
    )
    .unwrap();
    drop(db);
    let (store, _) = open(dir.path());
    assert_eq!(kept(&store), walk(&store, &HashMap::new()));
    drop(store);
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    let stored: Vec<(String, u32, u32)> = db
        .prepare("SELECT group_key, total, unread FROM group_rollups")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(stored, vec![("thread:root".into(), 1, 0)]);
}

#[test]
fn a_group_read_is_one_transaction_that_survives_a_crash_and_spares_later_news() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    for i in 0..50 {
        child(&store, &format!("c{i}"), "root");
        store
            .append(&tid(&format!("c{i}")), full_run("r", "i", "done"))
            .unwrap();
    }
    // a thread in the middle of a run: its card row lags its log
    child(&store, "busy", "root");
    store
        .append(
            &tid("busy"),
            vec![
                input("i", "go"),
                started("r", &["i"]),
                accepted("r"),
                answer("r", "m1", "one"),
            ],
        )
        .unwrap();
    let (epoch, seen) = epoch_and_seq(&store, "thread:root");
    let card_seq = store.card_head();
    store
        .append(&tid("c7"), vec![notified("after the person looked")])
        .unwrap();
    let got = store
        .rollups()
        .mark_group_read("thread:root", seen, &epoch)
        .unwrap();
    assert_eq!((got.marked, got.unread), (50, 1));
    assert_eq!(
        store.rollups().unread_of(&[tid("c7"), tid("c8")]),
        vec![true, false]
    );
    assert_eq!(store.rollups().unsynced_reads(1000).len(), 50);
    assert_eq!(store.card_head(), card_seq + 1, "a read numbers no card");
    testing::crash(store);

    let (store, _) = open(dir.path());
    while store.rollups().resolve_unread(100).settled > 0 {}
    let rows = store.rollups().rows(10);
    let row = rows
        .rows
        .iter()
        .find(|r| r.group_key == "thread:root")
        .unwrap();
    assert_eq!(row.total, 51);
    assert_eq!(
        store.rollups().unread_of(&[tid("c7"), tid("c8")]),
        vec![true, false]
    );
    assert_eq!(
        store.rollups().unsynced_reads(1000).len(),
        50,
        "still to be told to ui-state.json"
    );
    // the epoch of the row the person saw is gone
    assert!(
        store
            .rollups()
            .mark_group_read("thread:root", seen, &epoch)
            .is_err()
    );
}

#[test]
fn news_that_leaves_the_card_unchanged_is_after_the_person_looked() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    child(&store, "a", "root");
    store
        .append(
            &tid("a"),
            vec![
                input("i", "go"),
                started("r", &["i"]),
                accepted("r"),
                answer("r", "m", "same"),
            ],
        )
        .unwrap();
    let (epoch, seen) = epoch_and_seq(&store, "thread:root");
    let head = store.card_head();
    store
        .append(&tid("a"), vec![answer("r", "m2", "same")])
        .unwrap();
    assert_eq!(
        store.card_head(),
        head,
        "the case under test: no new cardSeq"
    );
    let got = store
        .rollups()
        .mark_group_read("thread:root", seen, &epoch)
        .unwrap();
    assert_eq!((got.marked, got.unread), (0, 1));
}

#[test]
fn a_group_read_that_cannot_be_written_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    child(&store, "a", "root");
    store.append(&tid("a"), full_run("r", "i", "done")).unwrap();
    let (epoch, seen) = epoch_and_seq(&store, "thread:root");
    testing::set_faults(
        &store,
        Faults {
            fail_cache_writes: true,
            ..Faults::default()
        },
    );
    assert!(
        store
            .rollups()
            .mark_group_read("thread:root", seen, &epoch)
            .is_err()
    );
    assert_eq!(store.rollups().unread_of(&[tid("a")]), vec![true]);
    assert!(store.rollups().unsynced_reads(10).is_empty());
    testing::set_faults(&store, Faults::default());
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.rollups().unread_of(&[tid("a")]), vec![true]);
}

#[test]
fn a_thread_created_again_under_a_deleted_id_starts_unread() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    child(&store, "a", "root");
    store.append(&tid("a"), full_run("r", "i", "done")).unwrap();
    let (epoch, seen) = epoch_and_seq(&store, "thread:root");
    store
        .rollups()
        .mark_group_read("thread:root", seen, &epoch)
        .unwrap();
    store.delete_thread(&tid("a")).unwrap();
    child(&store, "a", "root");
    store
        .append(&tid("a"), full_run("r", "i", "again"))
        .unwrap();
    assert_eq!(store.rollups().unread_of(&[tid("a")]), vec![true]);
    store.flush().unwrap();
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.rollups().unread_of(&[tid("a")]), vec![true]);
}

/// 100,000 stored children: the first answer and a page cost what they return.
#[test]
fn a_hundred_thousand_idle_children_cost_the_first_answer_nothing() {
    const CHILDREN: usize = 100_000;
    const OWNERS: usize = 400;
    let dir = tempfile::tempdir().unwrap();
    let template = {
        let (store, _) = open(dir.path());
        child(&store, "template", "o0");
        store
            .append(&tid("template"), full_run("r", "i", "done"))
            .unwrap();
        store.card(&tid("template")).unwrap().unwrap()
    };
    let mut index = goat2_thread_store::rollups::RollupIndex::default();
    let mut expected: HashMap<String, u32> = HashMap::new();
    for i in 0..OWNERS {
        let mut card = template.clone();
        card.id = tid(&format!("o{i}"));
        card.parent = None;
        index.put(&card);
    }
    let started = std::time::Instant::now();
    for i in 0..CHILDREN {
        let mut card = template.clone();
        let owner = format!("o{}", i % OWNERS);
        card.id = tid(&format!("c{i:06}"));
        if let Some(parent) = &mut card.parent {
            parent.thread_id = tid(&owner);
        }
        if i % 10_000 == 0 {
            card.status = ThreadStatus::Running;
            card.active_run_id = Some(RunId::new("r"));
        }
        index.put(&card);
        index.note_scan(
            card.id.as_str(),
            if i % 3 == 0 { card.applied_seq } else { 0 },
            card.applied_seq,
        );
        if i % 3 == 0 {
            *expected.entry(format!("thread:{owner}")).or_default() += 1;
        }
    }
    let built = started.elapsed();

    let started = std::time::Instant::now();
    let first = index.select(35, &[], &[]);
    let rows = index.first_rows(&Epoch::new("e"), first.ids.iter().map(|id| &**id), 500);
    let answered = started.elapsed();
    let started = std::time::Instant::now();
    let page = index
        .page("thread:o7", GroupPageFilter::Completed, None, 25)
        .unwrap();
    let paged = started.elapsed();
    println!("{CHILDREN} children: built {built:?}, first answer {answered:?}, page {paged:?}");

    let active = CHILDREN / 10_000;
    assert_eq!(first.ids.len(), active + 35);
    assert_eq!(rows.totals.total as usize, CHILDREN + OWNERS);
    assert_eq!(rows.totals.running as usize, active);
    assert_eq!(rows.group_count as usize, OWNERS + 1);
    for row in rows.rows.iter().filter(|r| r.kind == GroupKind::Thread) {
        assert_eq!(row.total as usize, CHILDREN / OWNERS);
        assert_eq!(row.unread, expected[&row.group_key], "{}", row.group_key);
    }
    assert_eq!(page.ids.len(), 25);

    let one = index.group_row("thread:o3").unwrap();
    let marked = index.mark_group("thread:o3", one.latest_seq).unwrap();
    assert_eq!(marked.len() as u32, one.unread);
    assert_eq!(index.group_row("thread:o3").unwrap().unread, 0);
    // generous for a loaded machine; a walk that clones the cards takes far longer
    assert!(answered.as_millis() < 50, "first answer took {answered:?}");
    let _ = (ReadState::default(), StoreOptions::default());
}
