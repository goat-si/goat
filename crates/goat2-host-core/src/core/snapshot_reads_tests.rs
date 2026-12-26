use std::sync::Arc;

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use crate::test_store::{created, filler};

#[tokio::test]
async fn serving_one_thousand_cold_cards_opens_no_thread_logs() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
        for n in 0..1000 {
            let id = format!("thread-{n}").into();
            store.create(&id, created()).unwrap();
            store.append(&id, filler(1)).unwrap();
        }
        store.flush().unwrap();
    }
    let (store, report) = LaneAStore::open_unsynced(dir.path()).unwrap();
    assert_eq!(report.logs_opened, 0);
    let store = Arc::new(store);
    let host = Host::open(
        HostOptions::new(
            dir.path().to_owned(),
            1,
            "test".into(),
            dir.path().display().to_string(),
        ),
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let cards = store.cards_after(None).cards;
    assert_eq!(cards.len(), 1000);
    for card in cards {
        let (_, needs_refresh) = host.serve_snapshot_card(card);
        assert!(
            !needs_refresh,
            "seeded thread_marks must resolve cold snapshots without scheduling background scans"
        );
    }
    assert_eq!(
        goat2_thread_store::testing::verified_slots(store.raw_store()),
        0,
        "distinct cold thread logs touched while serving the seeded index snapshot"
    );
    drop(host);
    drop(store);

    // Legacy index without `thread_marks` falls back to `needs_refresh = true` while still
    // opening zero thread logs during the snapshot pass.
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    db.execute_batch("DROP TABLE thread_marks; DROP TABLE group_rollups;")
        .unwrap();
    drop(db);
    let (legacy_store, report) = LaneAStore::open_unsynced(dir.path()).unwrap();
    assert_eq!(report.logs_opened, 0);
    let legacy_store = Arc::new(legacy_store);
    let legacy_host = Host::open(
        HostOptions::new(
            dir.path().to_owned(),
            2,
            "test".into(),
            dir.path().display().to_string(),
        ),
        legacy_store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let legacy_cards = legacy_store.cards_after(None).cards;
    assert_eq!(legacy_cards.len(), 1000);
    for card in legacy_cards {
        let (_, needs_refresh) = legacy_host.serve_snapshot_card(card);
        assert!(needs_refresh);
    }
    assert_eq!(
        goat2_thread_store::testing::verified_slots(legacy_store.raw_store()),
        0,
        "distinct cold thread logs touched while serving the legacy index snapshot"
    );
}
