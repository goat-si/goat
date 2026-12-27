//! Lane goat2_mcp_reply_delivery S1 (docs/lanes/goat2_mcp_reply_delivery.md): a reply wait on a
//! thread of another machine goes to that machine (`remote_dispatch.wait_reply/1`), which follows its
//! own log and answers the reply to the caller's own message. GOAT 1 forwards remote waits the same
//! way, with a 60 s answer margin (apps/server/src/mcp/HostThreadsMcpService.ts:729-760 @916b5ccc1b2).

use super::delegation_delivery::connect;
use super::*;
use goat2_host::api::ThreadWaitArgs;

fn remote_reply_args(
    id: &ThreadId,
    after: Option<u64>,
    input: Option<&str>,
    ms: u64,
) -> ThreadWaitArgs {
    ThreadWaitArgs {
        thread_id: id.clone(),
        timeout_ms: Some(ms),
        host: Some("peer-b".into()),
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: after,
        input_id: input.map(goat2_contracts::InputId::new),
        return_reply: Some(true),
    }
}

async fn next_turn(fake: &FakeEngine, id: &ThreadId, after: &str) -> String {
    let start = Instant::now();
    loop {
        if let Some(turn) = fake.active_turn(id).filter(|turn| turn != after) {
            return turn;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "next run on {id}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_remote_send_waits_for_the_reply_to_its_own_message_on_the_other_machine() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    // Queue the remote MCP message behind the person's active run as a separate follow-up run
    // (remote MCP sends steer on steerable engines and degrade to Followup without steering).
    peer_b.fake.without_steering();
    connect(&peer_a, &peer_b);
    let (_coord_id, coord) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "rw-coord",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    // A thread on B that a person is using: its own run is in front of the caller's message.
    let (target, _) = create_active_thread(
        &peer_b.host,
        &peer_b.fake,
        "rw-target",
        "Target",
        RuntimeMode::Auto,
    )
    .await;
    let first_turn = peer_b.fake.active_turn(&target).expect("target running");

    // A remote wait without reply arguments waits for the run on that machine (run_wait.rs); here
    // the person's run is still going, so the peer's own deadline answers.
    let plain = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_wait(
                &coord,
                ThreadWaitArgs {
                    after_seq: None,
                    input_id: None,
                    return_reply: None,
                    ..remote_reply_args(&target, None, None, 10)
                },
            )
            .await,
    );
    assert_eq!(plain["released"], "timeout", "{plain}");
    assert_eq!(plain["host"], "peer-b", "{plain}");

    let host = peer_a.host.clone();
    let (me, to) = (coord.clone(), target.clone());
    let sent = tokio::spawn(async move {
        host.mcp()
            .thread_send(
                &me,
                ThreadSendArgs {
                    thread_id: to,
                    host: Some("peer-b".into()),
                    text: "remote question".into(),
                    mode: Some(InputMode::Followup),
                    client_request_id: Some("rw-remote-1".into()),
                    wait_for_reply: Some(true),
                    wait_timeout_ms: Some(30_000),
                    reply_to: None,
                    attachments: None,
                    purpose: None,
                    subject: None,
                },
            )
            .await
    });
    wait_for_log_matching(&peer_b.host, &target, "the remote message", |text| {
        text.contains("remote question")
    })
    .await;
    assert!(peer_b.fake.finish_turn(&target, "answer to the person"));
    next_turn(&peer_b.fake, &target, &first_turn).await;
    assert!(peer_b.fake.finish_turn(&target, "remote answer"));

    let value = unwrap_ok(sent.await.unwrap());
    assert_eq!(value["host"], "peer-b", "{value}");
    let baseline = value["baselineSeq"]
        .as_u64()
        .expect("baselineSeq from the peer");
    let input = value["inputId"].as_str().unwrap().to_owned();
    let reply = &value["reply"];
    assert_eq!(reply["outcome"], "replied", "{value}");
    assert_eq!(reply["replyText"], "remote answer", "{value}");
    assert_eq!(reply["inputId"], input.as_str(), "{value}");
    assert_eq!(reply["host"], "peer-b", "{value}");

    // The run has ended: a direct remote wait finds the same reply at once.
    let again = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_wait(
                &coord,
                remote_reply_args(&target, Some(baseline), Some(&input), 1_000),
            )
            .await,
    );
    assert_eq!(again["outcome"], "replied", "{again}");
    assert_eq!(again["replyText"], "remote answer", "{again}");
    // Nothing runs there now and nothing ended after that reply.
    let idle = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_wait(
                &coord,
                remote_reply_args(&target, again["nextAfterSeq"].as_u64(), None, 2_000),
            )
            .await,
    );
    assert_eq!(idle["outcome"], "idle", "{idle}");

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
