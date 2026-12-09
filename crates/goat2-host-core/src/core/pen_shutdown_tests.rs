use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn test_host(dir: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

/// #4766: shutdown asks the Pen service to stop and waits for it to finish (it stops its
/// goat2-pen with SIGTERM and the supervisor's grace), instead of aborting it and returning while
/// goat2-pen still runs.
#[tokio::test]
async fn shutdown_waits_for_the_pen_service_to_stop_its_pen() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let (stop, mut stopping) = tokio::sync::watch::channel(false);
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = stopped.clone();
    let task = tokio::spawn(async move {
        let _ = stopping.wait_for(|stop| *stop).await;
        // The supervisor's SIGTERM grace and reap take a while.
        // discipline-allow: test-fixed-sleep stands in for the stop's own duration; nothing is read back after it
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        done.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(
        host.set_pen_service(PenServiceTask::new(task, stop))
            .is_ok()
    );
    host.shutdown().await;
    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
}

/// A Pen service that does not end on the signal is aborted after the budget.
#[tokio::test(start_paused = true)]
async fn a_pen_service_that_ignores_the_stop_is_aborted_after_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let (stop, _stopping) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(std::future::pending::<()>());
    let probe = task.abort_handle();
    assert!(
        host.set_pen_service(PenServiceTask::new(task, stop))
            .is_ok()
    );
    host.shutdown().await;
    assert!(probe.is_finished());
}
