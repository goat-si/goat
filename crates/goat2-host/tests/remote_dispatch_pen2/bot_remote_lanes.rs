//! Wave 6 (docs/lanes/goat2_bot_redesign.md, GOAT2_BOT_WATCHDOG): a bot's `task.create` on another
//! machine holds a lane of its work ledger until the peer's result reaches the bot's host, and a
//! launch that never started on the peer frees its lane at once.

use super::*;

use goat2_contracts::{BotId, BotRole};
use goat2_host::bot::{watchdog, work_ledger};

async fn bot_peer(node: &str) -> PeerNodeHarness {
    make_peer_with(node, &["peer-a", "peer-b"], manual_script(), |opts| {
        opts.bot_watchdog = true;
    })
    .await
}

/// The main bot's own thread as an MCP caller in a run.
fn bot_caller(host: &Host) -> (BotId, Caller) {
    let bot = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .expect("the main bot");
    let run = RunId::new("run_bot_remote");
    host.runtime_update(&bot.session_thread_id, |rt| {
        rt.kind = Some(ThreadKind::Bot);
        rt.active_run = Some(run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: bot.session_thread_id,
        run_id: run,
        kind: ThreadKind::Bot,
    };
    (bot.bot_id, caller)
}

fn remote(title: &str, key: &str) -> TaskCreateArgs {
    TaskCreateArgs {
        title: Some(title.into()),
        ..delegation_delivery::remote_task(&format!("do {title}"), key)
    }
}

fn workers(host: &Host) -> usize {
    host.store()
        .cards()
        .iter()
        .filter(|c| c.kind == ThreadKind::Worker)
        .count()
}

async fn until(label: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {label}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_bots_remote_task_holds_a_lane_until_the_peers_result() {
    let a = bot_peer("peer-a").await;
    let b = bot_peer("peer-b").await;
    delegation_delivery::connect(&a, &b);
    let (bot, caller) = bot_caller(&a.host);
    work_ledger::with(&a.host, |l| l.set_max_lanes(&bot, 1));

    let first = unwrap_ok(
        a.host
            .mcp()
            .task_create(&caller, remote("Remote one", "bot-remote-1"))
            .await,
    );
    let worker = ThreadId::new(first["threadId"].as_str().unwrap().to_owned());
    assert!(b.host.store().card(&worker).is_some(), "runs on peer B");
    work_ledger::with(&a.host, |l| {
        let e = l
            .entry_for_thread(&worker)
            .expect("the lane is held for the remote worker");
        assert_eq!(e.state, work_ledger::WorkState::Running);
        assert_eq!(e.remote.as_ref().map(|r| r.host.as_str()), Some("peer-b"));
        assert_eq!(l.running(&bot), 1);
    });

    // Every lane busy: queued on the bot's host, nothing sent to the peer.
    let before = workers(&b.host);
    let queued = unwrap_ok(
        a.host
            .mcp()
            .task_create(&caller, remote("Remote two", "bot-remote-2"))
            .await,
    );
    assert_eq!(queued["admission"], "QUEUED", "{queued}");
    assert_eq!(workers(&b.host), before);

    // A keyed retry reaches the peer, which answers it from its record; nothing new is held.
    let again = unwrap_ok(
        a.host
            .mcp()
            .task_create(&caller, remote("Remote one", "bot-remote-1"))
            .await,
    );
    assert_eq!(again["threadId"], first["threadId"]);
    work_ledger::with(&a.host, |l| {
        assert_eq!(l.entries.len(), 2, "{:?}", l.entries)
    });

    // The worker's progress report keeps the lane.
    let worker_caller = wait_for_active_caller(&b.host, &b.fake, &worker).await;
    unwrap_ok(
        b.host
            .mcp()
            .origin_report(
                &worker_caller,
                OriginReportArgs {
                    status: OriginReportStatus::Progress,
                    summary: "halfway".into(),
                    client_request_id: Some("progress-1".into()),
                    attachments: None,
                },
            )
            .await,
    );
    work_ledger::with(&a.host, |l| {
        assert_eq!(l.running(&bot), 1);
        assert!(l.entry_for_thread(&worker).is_some());
    });

    // The worker's run ends on peer B: its report frees the lane for the queued piece.
    b.fake.finish_turn(&worker, "Remote one finished");
    until("the peer's result settles the lane", || {
        work_ledger::with(&a.host, |l| l.entry_for_thread(&worker).is_none())
    })
    .await;
    work_ledger::with(&a.host, |l| {
        let e = l
            .entries
            .iter()
            .find(|e| e.state == work_ledger::WorkState::Running)
            .expect("the queued piece took the lane");
        assert_eq!(e.work_key, "remote two");
        assert!(l.outbox.iter().any(|o| matches!(
            &o.notice,
            watchdog::Notice::Promoted { promotion } if promotion.work_key == "remote two"
        )));
    });

    // A keyed retry of the finished work reaches the peer (a lane is free again), which answers
    // it from its record: no report will come for it, so it holds no lane.
    work_ledger::with(&a.host, |l| l.set_max_lanes(&bot, 2));
    // The reports woke the bot: it calls from that run now.
    let caller = wait_for_active_caller(&a.host, &a.fake, &caller.thread_id).await;
    let replay = unwrap_ok(
        a.host
            .mcp()
            .task_create(&caller, remote("Remote one", "bot-remote-1"))
            .await,
    );
    assert_eq!(replay["threadId"], first["threadId"]);
    assert_eq!(replay["deduplicated"], true, "{replay}");
    work_ledger::with(&a.host, |l| {
        assert!(
            !l.entries.iter().any(|e| e.work_key == "remote one"),
            "{:?}",
            l.entries
        );
        assert_eq!(l.running(&bot), 1, "only the promoted piece");
    });

    a.host.shutdown().await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_bots_remote_launch_that_never_started_frees_its_lane_at_once() {
    let a = bot_peer("peer-a").await;
    let b = bot_peer("peer-b").await;
    delegation_delivery::connect(&a, &b);
    let (bot, caller) = bot_caller(&a.host);
    work_ledger::with(&a.host, |l| l.set_max_lanes(&bot, 1));

    // Peer B no longer takes this machine: the launch fails before its frame leaves.
    b.access
        .set_members(["peer-b".to_owned()].into_iter().collect());
    let unreachable = a
        .host
        .mcp()
        .task_create(&caller, remote("Never sent", "bot-never-sent"))
        .await;
    assert!(
        matches!(unreachable, SurfaceResult::Error { .. }),
        "{unreachable:?}"
    );
    work_ledger::with(&a.host, |l| {
        assert!(l.entries.is_empty(), "{:?}", l.entries)
    });

    // Back on the mesh, peer B refuses the frame itself (a title over 200 characters).
    b.access.set_members(
        ["peer-a".to_owned(), "peer-b".to_owned()]
            .into_iter()
            .collect(),
    );
    let too_long = format!("Refused {}", "x".repeat(200));
    let refused = a
        .host
        .mcp()
        .task_create(&caller, remote(&too_long, "bot-refused"))
        .await;
    match refused {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
        other => panic!("expected the peer's refusal: {other:?}"),
    }
    work_ledger::with(&a.host, |l| {
        assert!(l.entries.is_empty(), "{:?}", l.entries)
    });

    // The one lane is free for the next piece.
    let started = unwrap_ok(
        a.host
            .mcp()
            .task_create(&caller, remote("Accepted", "bot-accepted"))
            .await,
    );
    assert!(started["threadId"].is_string(), "{started}");
    work_ledger::with(&a.host, |l| assert_eq!(l.running(&bot), 1));

    a.host.shutdown().await;
    b.host.shutdown().await;
}
