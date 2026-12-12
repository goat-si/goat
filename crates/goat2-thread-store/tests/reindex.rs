//! #5518: what a start reports for thread folders it indexed without a row, and the forced full
//! rebuild `goat2 doctor --reindex-threads` asks for.

mod common;

use common::*;
use goat2_thread_store::{IndexOutcome, Store, StoreError, StoreOptions};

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
fn a_start_names_the_folders_it_found_without_a_row() {
    let source = thread_elsewhere("t-found");
    let dir = complete_data_folder();
    copy_dir(
        &source.path().join("threads").join("t-found"),
        &dir.path().join("threads").join("t-found"),
    );
    let (_store, report) = open(dir.path());
    assert!(matches!(report.index, IndexOutcome::Loaded));
    assert_eq!(report.discovered, vec!["t-found".to_string()]);
    let (_, report) = {
        drop(_store);
        open(dir.path())
    };
    assert!(report.discovered.is_empty());
}

#[test]
fn open_reindexing_rebuilds_every_card_from_the_folders() {
    let dir = complete_data_folder();
    let before = {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t-two")), created("two", "/other"))
            .unwrap();
        store
            .append(&tid("t-two"), full_run("r1", "i1", "two"))
            .unwrap();
        let cards = vec![
            store.card(&tid("t-local")).unwrap().unwrap(),
            store.card(&tid("t-two")).unwrap().unwrap(),
        ];
        store.close().unwrap();
        cards
    };
    // A stale row the folders no longer back: a rebuild drops it.
    {
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        db.execute("INSERT INTO cards (id, doc) VALUES ('t-gone', NULL)", [])
            .unwrap();
    }
    let (store, report) = Store::open_reindexing(dir.path(), StoreOptions::default()).unwrap();
    assert!(
        matches!(&report.index, IndexOutcome::Rebuilt { reason, complete: true } if reason == "requested"),
        "{:?}",
        report.index
    );
    assert_eq!(report.logs_opened, 2);
    assert_eq!(report.threads, 2);
    for card in &before {
        assert!(same_card(&store.card(&card.id).unwrap().unwrap(), card));
    }
    assert!(store.card(&tid("t-gone")).unwrap().is_none());
    store.close().unwrap();
    let (_, report) = open(dir.path());
    assert!(
        matches!(report.index, IndexOutcome::Loaded),
        "{:?}",
        report.index
    );
    assert_eq!(report.logs_opened, 0);
}

#[test]
fn open_reindexing_is_refused_while_another_store_holds_the_folder() {
    let dir = complete_data_folder();
    let (_held, _) = open(dir.path());
    assert!(Store::lock_held(dir.path()).unwrap());
    match Store::open_reindexing(dir.path(), StoreOptions::default()) {
        Err(StoreError::Locked) => {}
        Err(other) => panic!("expected Locked, got {other:?}"),
        Ok(_) => panic!("expected Locked, the folder opened"),
    }
}
