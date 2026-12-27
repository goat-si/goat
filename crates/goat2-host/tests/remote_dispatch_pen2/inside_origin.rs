//! The vouch of a launch over Pen 2 (`remote_dispatch.inside_origin/1`, owner 2026-12-26): a bot's
//! full-access work on another machine uses apps without the per-app computer use card, and a
//! launch with an outsider or a lower mode behind it keeps the card.

use super::*;
use goat2_host::cua::desk::{is_full_access_app_run, is_full_access_cua_run};

async fn remote_task(from: &PeerNodeHarness, caller: &Caller, key: &str) -> ThreadId {
    let task = unwrap_ok(
        from.host
            .mcp()
            .task_create(
                caller,
                serde_json::from_value(serde_json::json!({
                    "task": format!("Tidy the desktop on Peer B: {key}"),
                    "cwd": "/tmp",
                    "host": "peer-b",
                    "clientRequestId": key
                }))
                .unwrap(),
            )
            .await,
    );
    let id = task["threadId"].as_str().or(task["childThreadId"].as_str());
    ThreadId::new(
        id.unwrap_or_else(|| panic!("no thread id in {task}"))
            .to_owned(),
    )
}

async fn remote_launch(from: &PeerNodeHarness, caller: &Caller, key: &str) -> ThreadId {
    let launched = unwrap_ok(
        from.host
            .mcp()
            .thread_launch(
                caller,
                serde_json::from_value(serde_json::json!({
                    "title": "Desktop work",
                    "host": "peer-b",
                    "cwd": "/tmp",
                    "scratch": true,
                    "message": "Open Finder on Peer B",
                    "notifyOnCompletion": false,
                    "clientRequestId": key
                }))
                .unwrap(),
            )
            .await,
    );
    ThreadId::new(launched["threadId"].as_str().expect("threadId").to_owned())
}

async fn remote_send(
    from: &PeerNodeHarness,
    caller: &Caller,
    to: &ThreadId,
    key: &str,
) -> SurfaceResult {
    let args = serde_json::json!({
        "threadId": to,
        "host": "peer-b",
        "text": "Now open Mail",
        "clientRequestId": key
    });
    let args = serde_json::from_value(args).unwrap();
    from.host.mcp().thread_send(caller, args).await
}

async fn finish(peer: &PeerNodeHarness, thread: &ThreadId, run: &Caller) {
    assert!(peer.fake.finish_turn(thread, "done"));
    let start = Instant::now();
    while peer.host.runtime_of(thread).and_then(|rt| rt.active_run) == Some(run.run_id.clone()) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{thread} did not finish"
        );
        // discipline-allow: test-fixed-sleep polling host state in test
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn next_run(peer: &PeerNodeHarness, thread: &ThreadId, after: &Caller) -> Caller {
    let start = Instant::now();
    loop {
        if let Some(run_id) = peer.host.runtime_of(thread).and_then(|rt| rt.active_run)
            && run_id != after.run_id
        {
            return Caller {
                run_id,
                ..after.clone()
            };
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no new run on {thread}"
        );
        // discipline-allow: test-fixed-sleep polling host state in test
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether `run` uses Finder without the card, and whether it counts as a person's run (foreground
/// control and the control gates).
async fn judged(peer: &PeerNodeHarness, run: &Caller) -> (bool, bool) {
    let app = Some("com.apple.finder");
    (
        is_full_access_app_run(&peer.host, &run.thread_id, &run.run_id, app).await,
        is_full_access_cua_run(&peer.host, &run.thread_id, &run.run_id).await,
    )
}

async fn admitted(peer: &PeerNodeHarness, thread: &ThreadId) -> (bool, bool) {
    let run = wait_for_active_caller(&peer.host, &peer.fake, thread).await;
    judged(peer, &run).await
}

#[tokio::test]
async fn a_bots_full_access_work_on_another_machine_needs_no_app_card() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    let dialer_a = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a);
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b);

    let bot = create_bot_thread(&peer_a.host, &peer_a.fake, "vouch").await;
    let card = peer_a.host.store().card(&bot.thread_id).unwrap();
    assert_eq!(card.engine.runtime_mode, RuntimeMode::FullAccess);

    let task = remote_task(&peer_a, &bot, "vouched-task").await;
    assert_eq!(admitted(&peer_b, &task).await, (true, false), "task.create");
    let launched = remote_launch(&peer_a, &bot, "vouched-launch").await;
    assert_eq!(
        admitted(&peer_b, &launched).await,
        (true, false),
        "thread.launch"
    );

    // The bot's next message is vouched for on its own.
    let run = wait_for_active_caller(&peer_b.host, &peer_b.fake, &launched).await;
    finish(&peer_b, &launched, &run).await;
    unwrap_ok(remote_send(&peer_a, &bot, &launched, "vouched-send").await);
    let sent = next_run(&peer_b, &launched, &run).await;
    assert_eq!(judged(&peer_b, &sent).await, (true, false), "thread.send");

    // Someone else's bot in full access: its machine does not vouch.
    let bot_id = card.bot_id.clone().unwrap();
    goat2_host::bot::registry::update_bot(&peer_a.host, &bot_id, |b| {
        b.trust_origin = goat2_contracts::BotTrustOrigin::InstalledTemplate;
    })
    .unwrap();
    let task = remote_task(&peer_a, &bot, "untrusted-task").await;
    let there = peer_b.host.store().card(&task).unwrap();
    assert_eq!(there.engine.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(
        admitted(&peer_b, &task).await,
        (false, false),
        "untrusted bot"
    );
    // It cannot write to a thread there at all: that guard comes first and is older than the vouch.
    let refused = surface_error(remote_send(&peer_a, &bot, &launched, "untrusted-send").await);
    assert_eq!(refused.reason, "cross_context_capability_denied");
    goat2_host::bot::registry::update_bot(&peer_a.host, &bot_id, |b| {
        b.trust_origin = goat2_contracts::BotTrustOrigin::LocalOwner;
    })
    .unwrap();

    // A lower mode stays lower on the other machine and asks there. Raised there by hand later, it
    // still has no vouch.
    let mode = |thread: &ThreadId, mode: &str| {
        serde_json::from_value::<ClientFrame>(serde_json::json!({
            "type": "change_thread",
            "reqId": format!("mode-{mode}-{thread}"),
            "clientRequestId": format!("mode-{mode}-{thread}"),
            "threadId": thread,
            "runtimeMode": mode
        }))
        .unwrap()
    };
    peer_a
        .host
        .command(mode(&bot.thread_id, "auto"))
        .await
        .unwrap();
    let task = remote_task(&peer_a, &bot, "lower-task").await;
    let there = peer_b.host.store().card(&task).unwrap();
    assert_eq!(there.engine.runtime_mode, RuntimeMode::Auto);
    assert_eq!(admitted(&peer_b, &task).await, (false, false), "auto");
    peer_b
        .host
        .command(mode(&task, "full-access"))
        .await
        .unwrap();
    assert_eq!(
        admitted(&peer_b, &task).await,
        (false, false),
        "raised later"
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
