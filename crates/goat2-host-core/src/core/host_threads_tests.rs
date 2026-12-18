//! A long-running host keeps per-thread fences and tracked task handles only while they are in
//! use: fences nobody holds and handles of finished tasks are dropped as new ones come.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::ThreadId;

use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn open() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    let (store, _) = LaneAStore::open(&path).unwrap();
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        BTreeMap::new(),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    (host, dir)
}

#[tokio::test]
async fn fences_nobody_holds_are_dropped_and_a_held_one_is_kept() {
    let (host, _dir) = open().await;
    let held = host.fence_lock(&ThreadId::new("held"));
    for n in 0..300 {
        drop(host.fence_lock(&ThreadId::new(format!("t{n}"))));
    }
    assert!(
        host.fence_entries() < 64,
        "{} fence entries after 300 threads were fenced once",
        host.fence_entries()
    );
    // The held fence survived every sweep: a second caller meets the same lock.
    let again = host.fence_lock(&ThreadId::new("held"));
    assert!(Arc::ptr_eq(&held, &again));
    let guard = held.try_lock().unwrap();
    assert!(
        again.try_lock().is_err(),
        "both callers serialize on one fence"
    );
    drop(guard);
    host.shutdown().await;
}

#[tokio::test]
async fn finished_task_handles_are_dropped_as_new_ones_are_tracked() {
    let (host, _dir) = open().await;
    let mark = host.tracked_tasks();
    for _ in 0..500 {
        let task = tokio::spawn(async {});
        host.track(&task);
        task.await.unwrap();
    }
    assert_eq!(
        host.tracked_tasks(),
        mark + 500,
        "tracking numbers count every task"
    );
    assert!(
        host.kept_task_handles() < 128,
        "{} handles kept after 500 finished tasks",
        host.kept_task_handles()
    );
    assert!(host.tracked_finished_since(mark));

    // A live task tracked later is still found by its number and can be stopped.
    #[cfg(unix)]
    {
        let live_mark = host.tracked_tasks();
        let live = tokio::spawn(std::future::pending::<()>());
        host.track(&live);
        assert!(!host.tracked_finished_since(live_mark));
        host.abort_tracked_since(live_mark);
        assert!(live.await.unwrap_err().is_cancelled());
        assert!(host.tracked_finished_since(live_mark));
    }
    host.shutdown().await;
}
