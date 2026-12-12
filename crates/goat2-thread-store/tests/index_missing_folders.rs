//! #5518: once `cards.sqlite` is complete, a thread folder that something other than the store put
//! in `threads/` (an importer, a restore from a backup) was never found, even after a restart:
//! `thread.read` answered `thread_not_found`. The next start now indexes it.

mod common;

use common::*;
use goat2_thread_store::contract::*;

/// Copy a thread folder from one data folder to another, as an importer or a restore would.
fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A finished thread written by another store, ready to copy.
fn thread_elsewhere(id: &str) -> tempfile::TempDir {
    let source = tempfile::tempdir().unwrap();
    let (store, _) = open(source.path());
    store
        .create_thread(Some(tid(id)), created(id, "/work"))
        .unwrap();
    store
        .append(&tid(id), full_run("r1", "i1", "imported question"))
        .unwrap();
    store.close().unwrap();
    source
}

/// A data folder whose card index is complete (`meta.complete = 1`) and holds one thread.
fn complete_data_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t-local")), created("local", "/work"))
            .unwrap();
        store
            .append(&tid("t-local"), full_run("r1", "i1", "local"))
            .unwrap();
        store.close().unwrap();
    }
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    let complete: String = db
        .query_row("SELECT value FROM meta WHERE key = 'complete'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(complete, "1");
    dir
}

#[test]
fn a_thread_folder_added_to_a_complete_index_is_found_at_the_next_start() {
    let source = thread_elsewhere("t-imported");
    let dir = complete_data_folder();
    copy_dir(
        &source.path().join("threads").join("t-imported"),
        &dir.path().join("threads").join("t-imported"),
    );

    let (store, report) = open(dir.path());
    let card = store
        .card(&tid("t-imported"))
        .unwrap()
        .expect("the added folder is indexed");
    assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));
    let page = store
        .read_page(&tid("t-imported"), card.applied_seq + 1, 100)
        .expect("the added thread reads");
    assert!(page.lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::InputAccepted(a) if a.text == "imported question"
    )));
    assert!(store.card(&tid("t-local")).unwrap().is_some());
    assert_eq!(report.threads, 2);
    assert_eq!(
        report.logs_opened, 1,
        "only the added folder's log is opened"
    );
    assert!(store.index_complete());
    store.close().unwrap();

    // Its row is stored: the start after that opens no log at all.
    let (store, report) = open(dir.path());
    assert!(store.card(&tid("t-imported")).unwrap().is_some());
    assert_eq!(report.logs_opened, 0);
}

#[test]
fn an_added_folder_without_card_json_is_folded_from_its_log() {
    let source = thread_elsewhere("t-bare");
    std::fs::remove_file(
        source
            .path()
            .join("threads")
            .join("t-bare")
            .join("card.json"),
    )
    .unwrap();
    let dir = complete_data_folder();
    copy_dir(
        &source.path().join("threads").join("t-bare"),
        &dir.path().join("threads").join("t-bare"),
    );
    let (store, report) = open(dir.path());
    let card = store.card(&tid("t-bare")).unwrap().expect("indexed");
    assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));
    assert_eq!(report.refolded, vec!["t-bare".to_string()]);
}

#[test]
fn an_added_folder_that_cannot_be_read_is_reported_and_left_in_place() {
    let dir = complete_data_folder();
    let broken = dir.path().join("threads").join("t-broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("goat.jsonl"), b"not a log\n").unwrap();
    let (store, report) = open(dir.path());
    assert!(store.card(&tid("t-broken")).unwrap().is_none());
    assert!(
        report.unindexed.iter().any(|p| p.thread_id == "t-broken"),
        "{:?}",
        report.unindexed
    );
    assert!(
        !store.index_complete(),
        "a folder without a card keeps the index incomplete"
    );
    assert!(broken.join("goat.jsonl").exists(), "nothing is deleted");
    assert!(store.card(&tid("t-local")).unwrap().is_some());
}

#[test]
fn folders_that_are_not_threads_are_ignored() {
    let dir = complete_data_folder();
    let threads = dir.path().join("threads");
    std::fs::create_dir_all(threads.join("t-empty")).unwrap();
    std::fs::create_dir_all(threads.join("not a thread id")).unwrap();
    std::fs::write(threads.join("t-file"), b"x").unwrap();
    let (store, report) = open(dir.path());
    assert_eq!(report.threads, 1);
    assert_eq!(report.logs_opened, 0);
    assert!(report.unindexed.is_empty(), "{:?}", report.unindexed);
    assert!(store.index_complete());
    assert!(threads.join("t-empty").exists());
}

#[test]
fn an_added_folder_that_fails_to_read_is_reported_and_the_store_still_opens() {
    let source = thread_elsewhere("t-copied");
    let dir = complete_data_folder();
    copy_dir(
        &source.path().join("threads").join("t-copied"),
        &dir.path().join("threads").join("t-copied"),
    );
    // Every read of a log or folder fails, as a folder another account owns would.
    let mut opts = goat2_thread_store::StoreOptions::default();
    opts.faults.fail_log_reads = true;
    let (store, report) = goat2_thread_store::Store::open(dir.path(), opts)
        .expect("a folder the store did not write never stops it from opening");
    assert!(
        report
            .unindexed
            .iter()
            .any(|p| p.thread_id == "t-copied" && p.detail.starts_with("i/o error")),
        "{:?}",
        report.unindexed
    );
    assert!(!store.index_complete());
    goat2_thread_store::testing::set_faults(&store, Default::default());
    assert!(store.card(&tid("t-local")).unwrap().is_some());
    assert!(store.card(&tid("t-copied")).unwrap().is_none());
}

#[test]
fn a_folder_whose_index_row_did_not_load_is_not_scanned_again() {
    let dir = complete_data_folder();
    // The row stays, but its card must be rebuilt from a log that no longer reads.
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    db.execute(
        "UPDATE cards SET doc = NULL, dirty = 1 WHERE id = 't-local'",
        [],
    )
    .unwrap();
    drop(db);
    let log = dir
        .path()
        .join("threads")
        .join("t-local")
        .join("goat.jsonl");
    std::fs::write(&log, b"not a log\n").unwrap();
    let (store, report) = open(dir.path());
    assert!(
        report.corrupt.iter().any(|p| p.thread_id == "t-local"),
        "{:?}",
        report.corrupt
    );
    assert!(report.unindexed.is_empty(), "{:?}", report.unindexed);
    assert!(
        store.index_complete(),
        "a row that did not load is not a folder the index lacks"
    );
}
