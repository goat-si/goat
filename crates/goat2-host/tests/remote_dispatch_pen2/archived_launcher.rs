//! #7240: reports from another machine never start a run on an archived launcher; they are kept.

use super::delegation_delivery::connect;
use super::*;

#[tokio::test]
async fn remote_reports_are_kept_on_an_archived_launcher_without_a_run() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&peer_a, &peer_b);
    let (coord, me) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-archived",
        "Old coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let args = serde_json::from_value(serde_json::json!({
        "title": "Remote lane", "host": "peer-b", "cwd": "/tmp", "scratch": true, "message": "work",
        "notifyOnCompletion": true, "clientRequestId": "launch-archived",
    }))
    .unwrap();
    let launched = unwrap_ok(peer_a.host.mcp().thread_launch(&me, args).await);
    let lane = ThreadId::new(launched["threadId"].as_str().unwrap());
    let lane_caller = wait_for_active_caller(&peer_b.host, &peer_b.fake, &lane).await;
    peer_a.fake.finish_turn(&coord, "waiting for the lane");
    let runs = |tag: fn(&LogEvent) -> bool| {
        let lines = peer_a.host.store().read_after(&coord, 0).unwrap();
        lines.iter().filter(|l| tag(&l.event)).count()
    };
    let started = || runs(|e| matches!(e, LogEvent::RunStarted(_)));
    let start = Instant::now();
    while runs(|e| matches!(e, LogEvent::RunFinished(_))) == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "launcher idle");
        // discipline-allow: test-fixed-sleep bounded poll until the launcher's run ends (20 s deadline above)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let archive = serde_json::from_value(serde_json::json!({
        "type": "archive_thread", "reqId": "r-arch", "clientRequestId": "arch-coord",
        "threadId": coord, "archived": true,
    }))
    .unwrap();
    peer_a.host.command(archive).await.unwrap();

    // An explicit report and the observed run end, each a wake before the fix.
    let report = serde_json::from_value(serde_json::json!({
        "status": "completed", "summary": "lane finished its work", "clientRequestId": "rep-1",
    }))
    .unwrap();
    let sent = unwrap_ok(peer_b.host.mcp().origin_report(&lane_caller, report).await);
    assert_eq!(sent["delivered"], true, "{sent}");
    wait_for_log_matching(&peer_a.host, &coord, "report kept", |t| {
        t.contains("lane finished its work")
    })
    .await;
    let start = Instant::now();
    while !peer_a.host.is_queue_held(&coord) && started() == 1 {
        assert!(start.elapsed() < Duration::from_secs(20), "kept or run");
        // discipline-allow: test-fixed-sleep bounded poll until the report is kept or runs (20 s deadline above)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(started(), 1, "a remote report ran an archived launcher");
    assert!(
        !peer_a
            .host
            .store()
            .fold(&coord)
            .unwrap()
            .queued_inputs
            .is_empty()
    );
    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
