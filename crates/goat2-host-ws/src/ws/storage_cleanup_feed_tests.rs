use super::*;
use goat2_contracts::storage_cleanup::{StorageCleanupReport, StorageCleanupRun};
use goat2_host_worktree::storage::StorageCleanup;

fn run(id: &str, state: &str) -> StorageCleanupRun {
    serde_json::from_value(serde_json::json!({
        "runId": id, "number": u64::from(id.as_bytes()[0] - b'a' + 1), "state": state, "trigger": "manual",
        "startedAt": "2026-12-07T00:00:00.000Z", "checked": 0, "total": 0,
        "counts": {"removed": 0, "kept": 0, "failed": 0}
    }))
    .unwrap()
}

fn report(run: &str, started: &str) -> StorageCleanupReport {
    serde_json::from_value(serde_json::json!({
        "runId": run, "trigger": "manual", "startedAt": started, "finishedAt": started,
        "entries": [], "counts": {"removed": 0, "kept": 0, "failed": 0},
        "omittedCount": 0, "bytesFreed": 0
    }))
    .unwrap()
}

async fn next(receiver: &mut mpsc::UnboundedReceiver<Outgoing>) -> serde_json::Value {
    let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .expect("a frame")
        .expect("open");
    serde_json::from_str(&item.into_text()).unwrap()
}

fn label(v: &serde_json::Value) -> String {
    match v["type"].as_str().unwrap() {
        "storage_cleanup_report" => {
            format!("report {}", v["report"]["runId"].as_str().unwrap_or("none"))
        }
        _ => format!(
            "run {} {}",
            v["run"]["runId"].as_str().unwrap(),
            v["run"]["state"].as_str().unwrap()
        ),
    }
}

#[tokio::test]
async fn a_run_end_is_sent_before_the_next_run_and_after_its_report() {
    let cleanup = StorageCleanup::default();
    // A late subscriber: run a ended (after its report) and run b started before it subscribed.
    cleanup.publish_run(run("a", "running"));
    cleanup.publish(report("a", "2026-12-07T00:00:01.000Z"));
    cleanup.publish_run(run("a", "finished"));
    cleanup.publish_run(run("b", "running"));
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let tx = Tx::new(sender, 64 << 20).for_subscription();
    let task = tokio::spawn(storage_cleanup_feed(
        cleanup.watch(),
        Some(cleanup.watch_run()),
        tx,
        "s".into(),
    ));
    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(label(&next(&mut receiver).await));
    }
    assert_eq!(got, ["report a", "run a finished", "run b running"]);
    // A slow subscriber: b ends (after its report) and c starts before the feed task runs again.
    cleanup.publish(report("b", "2026-12-07T00:00:02.000Z"));
    cleanup.publish_run(run("b", "finished"));
    cleanup.publish_run(run("c", "running"));
    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(label(&next(&mut receiver).await));
    }
    assert_eq!(got, ["report b", "run b finished", "run c running"]);
    // Two runs end before a new subscriber comes: it gets the latest report (it names its run, so a
    // client pairs it with d only) and every kept end in order.
    cleanup.publish(report("c", "2026-12-07T00:00:03.000Z"));
    cleanup.publish_run(run("c", "finished"));
    cleanup.publish_run(run("d", "running"));
    cleanup.publish(report("d", "2026-12-07T00:00:04.000Z"));
    cleanup.publish_run(run("d", "finished"));
    let (sender, mut late) = mpsc::unbounded_channel();
    let tx = Tx::new(sender, 64 << 20).for_subscription();
    let late_task = tokio::spawn(storage_cleanup_feed(
        cleanup.watch(),
        Some(cleanup.watch_run()),
        tx,
        "s2".into(),
    ));
    let mut got = Vec::new();
    for _ in 0..5 {
        got.push(label(&next(&mut late).await));
    }
    assert_eq!(
        got,
        [
            "report d",
            "run a finished",
            "run b finished",
            "run c finished",
            "run d finished"
        ]
    );
    task.abort();
    late_task.abort();
}
