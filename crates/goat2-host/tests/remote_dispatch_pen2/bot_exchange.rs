//! Bots on two machines talk to each other: one count, one result, one Stop
//! (docs/design/devlog/2026-12-25-bot-to-bot-ux.md D10).

use super::*;

use goat2_contracts::{
    BotExchangeActionKnown, BotExchangeLegState, BotExchangeReason, BotExchangeState,
    BotExchangeSummary, BotRole, CommandValue,
};
use goat2_host::api::WsHost as _;

pub(super) struct Pair {
    pub(super) a: PeerNodeHarness,
    pub(super) b: PeerNodeHarness,
    /// The conversation of the main bot on each machine.
    pub(super) bot_a: ThreadId,
    pub(super) bot_b: ThreadId,
}

pub(super) fn main_bot(host: &Host) -> ThreadId {
    (host.bots().into_iter().find(|b| b.role == BotRole::Main))
        .unwrap()
        .session_thread_id
}

pub(super) async fn pair() -> Pair {
    let peer = |node| make_peer_with(node, &["peer-a", "peer-b"], manual_script(), |_| {});
    let (a, b) = (peer("peer-a").await, peer("peer-b").await);
    delegation_delivery::connect(&a, &b);
    let (bot_a, bot_b) = (main_bot(&a.host), main_bot(&b.host));
    Pair { a, b, bot_a, bot_b }
}

pub(super) async fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
}

pub(super) async fn person(peer: &PeerNodeHarness, thread: &ThreadId, text: &str) {
    let frame = serde_json::json!({
        "type": "send_input", "reqId": text, "clientRequestId": text, "threadId": thread, "text": text, "mode": "followup"
    });
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    peer.host.command(frame).await.unwrap();
}

/// A run of `thread` was given `text`.
pub(super) async fn reads(peer: &PeerNodeHarness, thread: &ThreadId, text: &str) -> Caller {
    until(&format!("{thread} reads {text}"), || {
        peer.fake.calls().into_iter().any(|call| match call {
            FakeCall::Turn {
                thread_id, texts, ..
            }
            | FakeCall::Steer {
                thread_id, texts, ..
            } => &thread_id == thread && texts.iter().any(|t| t.contains(text)),
            _ => false,
        })
    })
    .await;
    wait_for_active_caller(&peer.host, &peer.fake, thread).await
}

pub(super) async fn send(
    from: &PeerNodeHarness,
    caller: &Caller,
    to: (&str, &ThreadId),
    text: &str,
) -> SurfaceResult {
    let args = serde_json::json!({
        "threadId": to.1, "host": to.0, "text": text, "clientRequestId": text.replace(' ', "-")
    });
    from.host
        .mcp()
        .thread_send(caller, serde_json::from_value(args).unwrap())
        .await
}

fn reason(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        _ => "sent".into(),
    }
}

pub(super) fn card(peer: &PeerNodeHarness, thread: &ThreadId) -> Option<BotExchangeSummary> {
    (peer
        .host
        .store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .rev())
    .find_map(|l| match l.event {
        LogEvent::BotExchangeChanged(c) => Some(c.exchange),
        _ => None,
    })
}

pub(super) async fn act(
    peer: &PeerNodeHarness,
    thread: &ThreadId,
    action: BotExchangeActionKnown,
    leg: Option<String>,
) -> CommandValue {
    let card = card(peer, thread).unwrap();
    let frame = ClientFrame::BotExchangeAction {
        req_id: "act".into(),
        client_request_id: format!("act-{action:?}"),
        thread_id: thread.clone(),
        exchange_id: card.exchange_id,
        action,
        revision: Some(card.revision),
        leg_id: leg,
        machine: None,
    };
    peer.host.command(frame).await.unwrap()
}

#[tokio::test]
async fn the_count_goes_on_across_machines() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "hop one").await);
    let cb = reads(&p.b, &p.bot_b, "hop one").await;
    unwrap_ok(send(&p.b, &cb, ("peer-a", &p.bot_a), "hop two").await);
    reads(&p.a, &p.bot_a, "hop two").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "hop three").await);
    reads(&p.b, &p.bot_b, "hop three").await;
    unwrap_ok(send(&p.b, &cb, ("peer-a", &p.bot_a), "hop four").await);
    reads(&p.a, &p.bot_a, "hop four").await;
    let fifth = send(&p.a, &ca, ("peer-b", &p.bot_b), "hop five").await;
    assert_eq!(reason(&fifth), "hop_limit", "{fifth:?}");
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn a_result_comes_back_from_the_other_machine_once() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    assert!(p.a.fake.finish_turn(&p.bot_a, "I asked the other machine."));
    reads(&p.b, &p.bot_b, "look up the price").await;
    until("the request on the card", || {
        card(&p.a, &p.bot_a).is_some_and(|c| c.state == BotExchangeState::Active)
    })
    .await;
    let to = card(&p.a, &p.bot_a).unwrap().latest_leg.unwrap().to;
    assert_eq!(
        (to.machine.as_deref(), &to.thread_id),
        (Some("peer-b"), &p.bot_b)
    );
    assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
    reads(&p.a, &p.bot_a, "It costs 42.").await;
    until("an answered request", || {
        card(&p.a, &p.bot_a).is_some_and(|c| {
            c.latest_leg
                .is_some_and(|l| l.state == BotExchangeLegState::Answered)
        })
    })
    .await;
    let results = (p.a.host.store().read_after(&p.bot_a, 0).unwrap().iter())
        .filter(
            |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("It costs 42.")),
        )
        .count();
    assert_eq!(results, 1);
    assert!(
        card(&p.b, &p.bot_b).is_none(),
        "the card is only where it started"
    );
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn stop_reaches_the_other_machine() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    reads(&p.b, &p.bot_b, "look up the price").await;
    until("a card", || card(&p.a, &p.bot_a).is_some()).await;
    act(&p.a, &p.bot_a, BotExchangeActionKnown::Stop, None).await;
    until("the run on the other machine ended", || {
        p.b.host
            .runtime_of(&p.bot_b)
            .is_none_or(|rt| rt.active_run.is_none())
    })
    .await;
    until("a stopped card", || {
        card(&p.a, &p.bot_a).is_some_and(|c| c.state == BotExchangeState::Stopped)
    })
    .await;
    let again = send(&p.a, &ca, ("peer-b", &p.bot_b), "once more").await;
    assert_eq!(reason(&again), "exchange_stopped");
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// What stands between two machines.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Offline,
    /// The other machine runs an older GOAT that keeps no count.
    Old,
    /// The message arrives and its receipt is lost.
    LostReceipt,
}

struct Between {
    link: Link,
    from: &'static str,
    to: Host,
    access: Arc<PeerAccess>,
}

#[async_trait]
impl PeerDialer for Between {
    async fn open_rpc_stream(&self, node: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use futures_util::{SinkExt, StreamExt};
        use goat2_contracts::{HostFrame, MeshHello};
        use goat2_host_peer::peer::{
            MESH_CAP_BOT_EXCHANGE, MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_SEND_MODE,
        };
        use tokio_tungstenite::tungstenite::Message;
        let (link, to, from) = (self.link, self.to.clone(), self.from);
        let access = self.access.clone();
        if link == Link::Offline {
            return Err(RemoteDialError::Unreachable(format!("{node} is asleep")));
        }
        let (client, server) = tokio::io::duplex(1 << 18);
        let name = node.to_owned();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let mut capabilities: Vec<String> = vec![
                MESH_CAP_REMOTE_DISPATCH.into(),
                MESH_CAP_REMOTE_SEND_MODE.into(),
            ];
            if link != Link::Old {
                capabilities.push(MESH_CAP_BOT_EXCHANGE.into());
            }
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "test".into(),
                },
                machine: serde_json::from_value(serde_json::json!({"nodeId":name,"name":name}))
                    .unwrap(),
            };
            let hello = serde_json::to_string(&hello).unwrap();
            ws.send(Message::Text(hello.into())).await.unwrap();
            let Some(Ok(frame)) = ws.next().await else {
                return;
            };
            let request: PeerRpcRequest = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if let (Link::Old, PeerRpcBody::SendThread { exchange, .. }) = (link, &request.body) {
                assert!(
                    exchange.is_none(),
                    "an older machine refuses what it does not know"
                );
            }
            let peer = Peer {
                node_id: from.into(),
                name: from.into(),
            };
            let response = to
                .handle_peer_rpc_with_access(&peer, request, &access)
                .await;
            if link != Link::LostReceipt {
                let response = serde_json::to_string(&response).unwrap();
                let _ = ws.send(Message::Text(response.into())).await;
            }
            let _ = ws.close(None).await;
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: node.into(),
            peer_name: node.into(),
            expect_device: Some(node.into()),
        })
    }
}

fn a_reaches_b_by(p: &Pair, link: Link) {
    p.a.host.set_peer_dialer(Arc::new(Between {
        link,
        from: "peer-a",
        to: p.b.host.clone(),
        access: p.b.access.clone(),
    }));
}

pub(super) async fn leg_when(
    peer: &PeerNodeHarness,
    thread: &ThreadId,
    state: BotExchangeLegState,
) -> BotExchangeSummary {
    until(&format!("a request that is {state:?}"), || {
        card(peer, thread).is_some_and(|c| c.latest_leg.is_some_and(|l| l.state == state))
    })
    .await;
    card(peer, thread).unwrap()
}

pub(super) fn inputs_with(peer: &PeerNodeHarness, thread: &ThreadId, text: &str) -> usize {
    (peer.host.store().read_after(thread, 0).unwrap().iter())
        .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains(text)))
        .count()
}

#[tokio::test]
async fn an_older_machine_gets_one_message_and_the_card_says_so() {
    let p = pair().await;
    a_reaches_b_by(&p, Link::Old);
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "first one").await);
    let shown = leg_when(&p.a, &p.bot_a, BotExchangeLegState::Sent).await;
    let outdated = Some(BotExchangeReason::RemoteOutdated);
    assert_eq!(shown.latest_leg.unwrap().reason, outdated);
    assert_eq!(
        (shown.state, shown.reason),
        (BotExchangeState::Attention, outdated)
    );
    let second = send(&p.a, &ca, ("peer-b", &p.bot_b), "second one").await;
    assert_eq!(reason(&second), "remote_outdated", "{second:?}");
    assert_eq!(inputs_with(&p.b, &p.bot_b, "second one"), 0);
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn a_message_to_a_sleeping_machine_can_be_sent_again_from_the_card() {
    let p = pair().await;
    a_reaches_b_by(&p, Link::Offline);
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    let failed = send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await;
    assert_eq!(reason(&failed), "peer_unreachable", "{failed:?}");
    let shown = leg_when(&p.a, &p.bot_a, BotExchangeLegState::NotSent).await;
    let offline = Some(BotExchangeReason::MachineOffline);
    assert_eq!(
        (shown.state, shown.reason),
        (BotExchangeState::Attention, offline)
    );
    let leg = shown.latest_leg.unwrap();
    assert!(leg.can_resend, "{leg:?}");
    assert!(p.a.fake.finish_turn(&p.bot_a, "The other machine sleeps."));

    delegation_delivery::connect(&p.a, &p.b);
    act(
        &p.a,
        &p.bot_a,
        BotExchangeActionKnown::Resend,
        Some(leg.leg_id),
    )
    .await;
    reads(&p.b, &p.bot_b, "look up the price").await;
    let shown = leg_when(&p.a, &p.bot_a, BotExchangeLegState::Sent).await;
    assert_eq!(
        (shown.leg_count, shown.state),
        (1, BotExchangeState::Active)
    );
    assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
    reads(&p.a, &p.bot_a, "It costs 42.").await;
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn a_lost_receipt_is_shown_as_unknown_and_sending_again_delivers_once() {
    let p = pair().await;
    a_reaches_b_by(&p, Link::LostReceipt);
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    let lost = send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await;
    assert_eq!(reason(&lost), "outcome_unknown", "{lost:?}");
    let shown = leg_when(&p.a, &p.bot_a, BotExchangeLegState::DeliveryUnknown).await;
    let unknown = Some(BotExchangeReason::DeliveryUnknown);
    assert_eq!(
        (shown.state, shown.reason),
        (BotExchangeState::Attention, unknown)
    );
    let leg = shown.latest_leg.unwrap();
    assert!(leg.can_resend, "{leg:?}");

    delegation_delivery::connect(&p.a, &p.b);
    act(
        &p.a,
        &p.bot_a,
        BotExchangeActionKnown::Resend,
        Some(leg.leg_id),
    )
    .await;
    leg_when(&p.a, &p.bot_a, BotExchangeLegState::Sent).await;
    assert_eq!(inputs_with(&p.b, &p.bot_b, "look up the price"), 1);
    assert!(p.a.fake.finish_turn(&p.bot_a, "I asked."));
    assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
    reads(&p.a, &p.bot_a, "It costs 42.").await;
    assert_eq!(inputs_with(&p.a, &p.bot_a, "It costs 42."), 1);
    let kept = p.a._dir.path().join("bot-exchange-text");
    until("the kept text is deleted", || {
        std::fs::read_dir(&kept).is_ok_and(|mut files| files.next().is_none())
    })
    .await;
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

#[tokio::test]
async fn a_run_that_waits_gets_the_result_of_the_other_machine_and_no_wake() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    let args = serde_json::json!({
        "threadId": p.bot_b, "host": "peer-b", "text": "look up the price", "clientRequestId": "w", "waitForReply": true, "waitTimeoutMs": 20000
    });
    let mcp = p.a.host.mcp();
    let (answer, ()) = tokio::join!(
        mcp.thread_send(&ca, serde_json::from_value(args).unwrap()),
        async {
            reads(&p.b, &p.bot_b, "look up the price").await;
            assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
        }
    );
    let answer = unwrap_ok(answer);
    assert_eq!(answer["reply"]["replyText"], "It costs 42.", "{answer}");
    assert!(p.a.fake.finish_turn(&p.bot_a, "It costs 42, she says."));
    leg_when(&p.a, &p.bot_a, BotExchangeLegState::Answered).await;
    until("the result is read for good on both machines", || {
        [&p.a, &p.b].iter().all(|peer| {
            let flows = std::fs::read_to_string(peer._dir.path().join("bot-exchanges.json"));
            flows.is_ok_and(|f| !f.contains("\"owed\"") && !f.contains("\"read\""))
        })
    })
    .await;
    assert_eq!(inputs_with(&p.a, &p.bot_a, "<bot_result>"), 0);
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// Work that goes round over three machines stops everywhere, and no machine waits for itself.
#[tokio::test]
async fn stop_goes_round_a_circle_of_machines() {
    let nodes = ["peer-a", "peer-b", "peer-c"];
    let mut peers = Vec::new();
    for node in nodes {
        peers.push(make_peer_with(node, &nodes, manual_script(), |_| {}).await);
    }
    for (at, peer) in peers.iter().enumerate() {
        let dialer = LoopbackMeshDialer::new(nodes[at], nodes[at]);
        for (other, target) in peers.iter().enumerate().filter(|(other, _)| *other != at) {
            dialer.register(nodes[other], nodes[other], target.streams.clone());
        }
        peer.host.set_peer_dialer(dialer);
    }
    let bots: Vec<ThreadId> = peers.iter().map(|p| main_bot(&p.host)).collect();
    person(&peers[0], &bots[0], "compare the prices").await;
    let ca = reads(&peers[0], &bots[0], "compare the prices").await;
    unwrap_ok(send(&peers[0], &ca, ("peer-b", &bots[1]), "leg one").await);
    let cb = reads(&peers[1], &bots[1], "leg one").await;
    unwrap_ok(send(&peers[1], &cb, ("peer-c", &bots[2]), "leg two").await);
    let cc = reads(&peers[2], &bots[2], "leg two").await;
    unwrap_ok(send(&peers[2], &cc, ("peer-a", &bots[0]), "leg three").await);
    reads(&peers[0], &bots[0], "leg three").await;
    until("a card", || card(&peers[0], &bots[0]).is_some()).await;
    act(&peers[0], &bots[0], BotExchangeActionKnown::Stop, None).await;
    until("a stopped card", || {
        card(&peers[0], &bots[0]).is_some_and(|c| c.state == BotExchangeState::Stopped)
    })
    .await;
    for at in [1, 2] {
        assert!(
            (peers[at].host.runtime_of(&bots[at])).is_none_or(|rt| rt.active_run.is_none()),
            "the card says stopped while {} still works",
            nodes[at]
        );
    }
    for peer in &peers {
        peer.host.shutdown().await;
    }
}

/// The answer is ready while the asking machine sleeps, and the machine that has it restarts before it could tell.
#[tokio::test]
async fn a_result_survives_a_sleeping_asker_and_a_restart_of_the_other_machine() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    assert!(p.a.fake.finish_turn(&p.bot_a, "I asked."));
    reads(&p.b, &p.bot_b, "look up the price").await;
    p.b.host
        .set_peer_dialer(LoopbackMeshDialer::new("peer-b", "peer-b"));
    assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
    until("the result is owed", || {
        let flows = std::fs::read_to_string(p.b._dir.path().join("bot-exchanges.json"));
        flows.is_ok_and(|f| f.contains("\"owed\""))
    })
    .await;
    let Pair { a, b, bot_a, .. } = p;
    b.host.shutdown().await;
    b.server.abort();
    let dir = b._dir;
    drop(b.host);
    let (b, settled) =
        delegation_delivery::make_bot_peer_at("peer-b", &["peer-a", "peer-b"], dir.path(), 2).await;
    delegation_delivery::connect(&a, &b);
    b.host.start(&settled).await.unwrap();
    reads(&a, &bot_a, "It costs 42.").await;
    leg_when(&a, &bot_a, BotExchangeLegState::Answered).await;
    assert_eq!(inputs_with(&a, &bot_a, "It costs 42."), 1);
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// A thread a bot launched on another machine ends, and the bot may ask another bot about it.
#[tokio::test]
async fn the_end_of_a_thread_launched_on_another_machine_goes_on_with_the_count() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "build it over there").await;
    let ca = reads(&p.a, &p.bot_a, "build it over there").await;
    let args = serde_json::json!({
        "title": "The build", "message": "build the app", "scratch": true, "host": "peer-b", "clientRequestId": "l"
    });
    let launched =
        p.a.host
            .mcp()
            .thread_launch(&ca, serde_json::from_value(args).unwrap())
            .await;
    let lane = ThreadId::new(unwrap_ok(launched)["threadId"].as_str().unwrap());
    assert!(p.a.fake.finish_turn(&p.bot_a, "The build runs."));
    reads(&p.b, &lane, "build the app").await;
    assert!(p.b.fake.finish_turn(&lane, "The build is done."));
    let ca = reads(&p.a, &p.bot_a, "The build is done.").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "check the build").await);
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// The waiting run read the answer of the other machine, and its own machine restarts before that run ends.
#[tokio::test]
async fn a_result_read_by_a_cut_off_run_comes_again() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    let args = serde_json::json!({"threadId": p.bot_b, "host": "peer-b", "text": "look up the price", "clientRequestId": "w", "waitForReply": true, "waitTimeoutMs": 20000});
    let mcp = p.a.host.mcp();
    let (answer, ()) = tokio::join!(
        mcp.thread_send(&ca, serde_json::from_value(args).unwrap()),
        async {
            reads(&p.b, &p.bot_b, "look up the price").await;
            assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
        }
    );
    unwrap_ok(answer);
    let Pair { a, b, bot_a, .. } = p;
    a.host.shutdown().await;
    a.server.abort();
    let dir = a._dir;
    drop(a.host);
    let (a, settled) =
        delegation_delivery::make_bot_peer_at("peer-a", &["peer-a", "peer-b"], dir.path(), 2).await;
    delegation_delivery::connect(&a, &b);
    a.host.start(&settled).await.unwrap();
    let start = Instant::now();
    while inputs_with(&a, &bot_a, "It costs 42.") == 0 && start.elapsed() < Duration::from_secs(12)
    {
        tokio::time::sleep(Duration::from_millis(50)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }

    assert_eq!(
        inputs_with(&a, &bot_a, "It costs 42."),
        1,
        "the result is lost"
    );
}

/// B passes part of the work to a machine whose receipt is lost, and answers without it.
#[tokio::test]
async fn a_lost_receipt_further_on_does_not_hold_the_answer_for_ever() {
    let nodes = ["peer-a", "peer-b", "peer-c"];
    let mut peers = Vec::new();
    for node in nodes {
        peers.push(make_peer_with(node, &nodes, manual_script(), |_| {}).await);
    }
    delegation_delivery::connect(&peers[0], &peers[1]);
    let bots: Vec<ThreadId> = peers.iter().map(|p| main_bot(&p.host)).collect();
    person(&peers[0], &bots[0], "compare the prices").await;
    let ca = reads(&peers[0], &bots[0], "compare the prices").await;
    unwrap_ok(send(&peers[0], &ca, ("peer-b", &bots[1]), "leg one").await);
    assert!(peers[0].fake.finish_turn(&bots[0], "I asked."));
    let cb = reads(&peers[1], &bots[1], "leg one").await;
    peers[1].host.set_peer_dialer(Arc::new(Between {
        link: Link::LostReceipt,
        from: "peer-b",
        to: peers[2].host.clone(),
        access: peers[2].access.clone(),
    }));
    send(&peers[1], &cb, ("peer-c", &bots[2]), "leg two").await;

    delegation_delivery::connect(&peers[0], &peers[1]);
    assert!(peers[1].fake.finish_turn(&bots[1], "It costs 42."));
    let start = Instant::now();
    while inputs_with(&peers[0], &bots[0], "It costs 42.") == 0
        && start.elapsed() < Duration::from_secs(10)
    {
        tokio::time::sleep(Duration::from_millis(50)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }

    assert_eq!(inputs_with(&peers[0], &bots[0], "It costs 42."), 1);
}

/// Two bots go on through threads each launches on the machine of the other.
#[tokio::test]
async fn threads_launched_on_another_machine_keep_the_count() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "compare the prices").await;
    reads(&p.a, &p.bot_a, "compare the prices").await;
    let mut sent_all = Vec::new();
    for n in 0..8 {
        let (here, bot, there, name, target) = if n % 2 == 0 {
            (&p.a, &p.bot_a, &p.b, "peer-b", &p.bot_b)
        } else {
            (&p.b, &p.bot_b, &p.a, "peer-a", &p.bot_a)
        };
        let caller = wait_for_active_caller(&here.host, &here.fake, bot).await;
        let args = serde_json::json!({"title": format!("Lane {n}"), "message": format!("task {n}"), "scratch": true, "host": name, "clientRequestId": format!("l{n}"), "notifyOnCompletion": false});
        let launched = here
            .host
            .mcp()
            .thread_launch(&caller, serde_json::from_value(args).unwrap())
            .await;
        let SurfaceResult::Ok { value, .. } = launched else {
            break;
        };
        let lane = ThreadId::new(value["threadId"].as_str().unwrap());
        let cl = reads(there, &lane, &format!("task {n}")).await;
        let args = serde_json::json!({"threadId": target, "text": format!("message {n}"), "clientRequestId": format!("m{n}")});
        let sent = there
            .host
            .mcp()
            .thread_send(&cl, serde_json::from_value(args).unwrap())
            .await;

        sent_all.push(reason(&sent));
        if reason(&sent) != "sent" {
            break;
        }
        reads(there, target, &format!("message {n}")).await;
        assert!(here.fake.finish_turn(bot, "Launched."));
    }
    assert!(
        sent_all.len() < 8 || sent_all.iter().any(|s| s != "sent"),
        "eight hand-offs in a row and no limit"
    );
}

/// A bot sets up a routine on the other machine. What the bot there hands on when it fires goes on with the count.
#[tokio::test]
async fn a_routine_set_up_on_another_machine_goes_on_with_the_count() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "compare the prices").await;
    let ca = reads(&p.a, &p.bot_a, "compare the prices").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "hop one").await);
    let cb = reads(&p.b, &p.bot_b, "hop one").await;
    let folder = p.a._dir.path().join("notes");
    std::fs::create_dir_all(&folder).unwrap();
    let project = serde_json::json!({
        "type": "create_project", "reqId": "p", "clientRequestId": "p", "title": "Notes", "workspaceRoot": folder
    });
    let project: ClientFrame = serde_json::from_value(project).unwrap();
    let made = p.a.host.command(project).await.unwrap();
    let project = made.project_created.unwrap().project.id;
    let args = serde_json::json!({
        "host": "peer-a", "projectId": project, "prompt": "look again", "title": "Look again", "clientRequestId": "k",
        "schedule": {"type": "interval", "everyMs": 86400000}
    });
    let made = (p.b.host.mcp())
        .surface_remote(&cb, "schedule.create", &args)
        .await
        .expect("a call for another machine");
    let SurfaceResult::Ok { value, .. } = made else {
        panic!("{made:?}")
    };
    let task = value["scheduledTaskId"].as_str().unwrap();
    let place = || {
        let text = std::fs::read_to_string(p.a._dir.path().join("bot-exchanges.json")).unwrap();
        let ledger: serde_json::Value = serde_json::from_str(&text).unwrap();
        (ledger["work"].as_array().unwrap().iter())
            .find(|w| w["id"] == format!("routine:{task}"))
            .map(|w| (w["at"]["hop"].clone(), w["at"]["flow"].clone()))
    };
    let (hop, flow) = place().expect("the routine has a place");
    assert_eq!(hop, 1);
    assert!(flow.as_str().unwrap().starts_with("peer_peer-b_"), "{flow}");
}

/// A machine opened again on its old folder.
async fn make_tuned_peer_at(
    node_id: &str,
    members: &[&str],
    path: &std::path::Path,
    generation: u64,
    tune: impl FnOnce(&mut HostOptions),
) -> (PeerNodeHarness, Vec<ThreadId>) {
    let mut opts = HostOptions::new(
        path.to_path_buf(),
        generation,
        "ui-token".into(),
        "/tmp".into(),
    )
    .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.child_coalesce = Duration::from_millis(10);
    opts.collect_window = Duration::from_millis(10);
    tune(&mut opts);
    // A restarted peer's aborted router task lets go of the old store a moment later.
    let start = Instant::now();
    let (store, report) = loop {
        match LaneAStore::open(path) {
            Ok(opened) => break opened,
            Err(error) if start.elapsed() < Duration::from_secs(10) => {
                let _ = error;
                tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
            }
            Err(error) => panic!("store of {node_id} stays locked: {error:?}"),
        }
    };
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(manual_script());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    let machine: MachineRef =
        serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id})).unwrap();
    host.set_machine(machine);
    let access = PeerAccess::new(node_id);
    access.set_members(
        members
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    );
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));
    let harness = PeerNodeHarness {
        _dir: tempfile::tempdir().unwrap(),
        host,
        fake,
        access,
        streams,
        server,
    };
    (harness, settled)
}

fn with_runner(opts: &mut HostOptions) {
    opts.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY);
    opts.scheduler_runner = Some(Arc::new(goat2_host_scheduler::SchedulerDispatch));
}

async fn pair_with_runner() -> Pair {
    let peer = |node| make_peer_with(node, &["peer-a", "peer-b"], manual_script(), with_runner);
    let (a, b) = (peer("peer-a").await, peer("peer-b").await);
    delegation_delivery::connect(&a, &b);
    let (bot_a, bot_b) = (main_bot(&a.host), main_bot(&b.host));
    Pair { a, b, bot_a, bot_b }
}

async fn project_on(peer: &PeerNodeHarness) -> String {
    let folder = peer._dir.path().join("notes");
    std::fs::create_dir_all(&folder).unwrap();
    let project = serde_json::json!({
        "type": "create_project", "reqId": "p", "clientRequestId": "p", "title": "Notes", "workspaceRoot": folder
    });
    let project: ClientFrame = serde_json::from_value(project).unwrap();
    let made = peer.host.command(project).await.unwrap();
    made.project_created.unwrap().project.id.to_string()
}

/// The person asks the bot on A for a daily routine on B. It fires a day later.
async fn daily_routine(hours: i64) -> String {
    let p = pair_with_runner().await;
    let project = project_on(&p.b).await;
    person(&p.a, &p.bot_a, "ask the bot over there every day").await;
    let ca = reads(&p.a, &p.bot_a, "ask the bot over there every day").await;
    let args = serde_json::json!({
        "host": "peer-b", "projectId": project, "prompt": "ask for the price", "title": "Daily", "clientRequestId": "k",
        "schedule": {"type": "interval", "everyMs": 86400000}
    });
    let made = (p.a.host.mcp())
        .surface_remote(&ca, "schedule.create", &args)
        .await
        .unwrap();
    let task = unwrap_ok(made)["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(p.a.fake.finish_turn(&p.bot_a, "It is set up."));
    let Pair { a, b, bot_b, .. } = p;
    b.host.shutdown().await;
    b.server.abort();
    let dir = b._dir;
    drop(b.host);
    let path = dir.path().join("bot-exchanges.json");
    let mut ledger = goat2_host::bot::board_collab::Ledger::load(&path).unwrap();
    for flow in &mut ledger.flows {
        flow.updated_at_ms -= hours * 60 * 60 * 1000;
    }
    ledger.save(&path).unwrap();
    let (b, settled) =
        make_tuned_peer_at("peer-b", &["peer-a", "peer-b"], dir.path(), 2, with_runner).await;
    b.host.start(&settled).await.unwrap();
    let ran = b
        .host
        .run_scheduled_task_now(&task, None)
        .await
        .unwrap()
        .to_mcp_json();
    let lane = ThreadId::new(ran["threadId"].as_str().unwrap());
    let caller = reads(&b, &lane, "ask for the price").await;
    let args =
        serde_json::json!({"threadId": bot_b, "text": "what is the price", "clientRequestId": "m"});
    let sent = (b.host.mcp())
        .thread_send(&caller, serde_json::from_value(args).unwrap())
        .await;
    let out = reason(&sent);
    a.host.shutdown().await;
    b.host.shutdown().await;
    out
}

#[tokio::test]
async fn a_routine_on_another_machine_asks_at_once() {
    assert_eq!(daily_routine(0).await, "sent");
}

#[tokio::test]
async fn a_routine_on_another_machine_asks_a_day_later() {
    assert_eq!(daily_routine(25).await, "sent");
}

/// The change of a routine on B is refused. The person's routine there must stay as it was.
#[tokio::test]
async fn a_refused_change_leaves_the_routine_of_the_person_alone() {
    let p = pair_with_runner().await;
    person(&p.b, &p.bot_b, "remind me").await;
    let cb = reads(&p.b, &p.bot_b, "remind me").await;
    let args = serde_json::json!({"prompt": "say the reminder", "title": "Reminder", "bindToCurrentThread": true, "clientRequestId": "k",
        "schedule": {"type": "interval", "everyMs": 86400000}});
    let made =
        p.b.host
            .mcp()
            .schedule_create(&cb, serde_json::from_value(args).unwrap())
            .await;
    let task = unwrap_ok(made)["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(p.b.fake.finish_turn(&p.bot_b, "I will."));
    let has_place = || {
        std::fs::read_to_string(p.b._dir.path().join("bot-exchanges.json")).is_ok_and(|text| {
            text.contains(&format!("routine:{task}"))
                || text.contains(&format!("routine-now:{task}"))
        })
    };
    assert!(!has_place());
    person(&p.a, &p.bot_a, "look at the routines").await;
    let ca = reads(&p.a, &p.bot_a, "look at the routines").await;
    let args =
        serde_json::json!({"host": "peer-b", "scheduledTaskId": task, "bindToCurrentThread": true});
    let changed = (p.a.host.mcp())
        .surface_remote(&ca, "schedule.update", &args)
        .await
        .unwrap();
    assert!(
        matches!(changed, SurfaceResult::Error { .. }),
        "{changed:?}"
    );
    assert!(
        !has_place(),
        "a refused call moved the person's routine into the exchange of another machine"
    );
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// The person at A reads and stops the exchange of a conversation on B.
#[tokio::test]
async fn a_person_reads_and_stops_the_exchange_of_another_machine() {
    let p = pair().await;
    person(&p.b, &p.bot_b, "compare the prices").await;
    let cb = reads(&p.b, &p.bot_b, "compare the prices").await;
    unwrap_ok(send(&p.b, &cb, ("peer-a", &p.bot_a), "look up the price").await);
    reads(&p.a, &p.bot_a, "look up the price").await;
    until("a card", || card(&p.b, &p.bot_b).is_some()).await;
    let id = card(&p.b, &p.bot_b).unwrap().exchange_id;
    let frame = |kind: &str, more: serde_json::Value| {
        let mut f = serde_json::json!({"type": kind, "reqId": kind, "clientRequestId": kind, "threadId": p.bot_b, "machine": {"nodeId": "peer-b", "name": "peer-b"}});
        for (k, v) in more.as_object().unwrap() {
            f[k] = v.clone();
        }
        serde_json::from_value::<ClientFrame>(f).unwrap()
    };
    let list =
        p.a.host
            .command(frame("bot_exchange_list", serde_json::json!({})))
            .await
            .unwrap();
    assert_eq!(list.bot_exchanges.unwrap().exchanges.len(), 1);
    let page =
        p.a.host
            .command(frame(
                "bot_exchange_read",
                serde_json::json!({"exchangeId": id}),
            ))
            .await
            .unwrap();
    assert_eq!(page.bot_exchange_page.unwrap().legs.len(), 1);
    p.a.host
        .command(frame(
            "bot_exchange_action",
            serde_json::json!({"exchangeId": id, "action": "stop"}),
        ))
        .await
        .unwrap();
    until("the run on A ended", || {
        p.a.host
            .runtime_of(&p.bot_a)
            .is_none_or(|rt| rt.active_run.is_none())
    })
    .await;
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// B refuses to change a routine that may do more than the caller.
#[tokio::test]
async fn a_change_refused_by_the_other_machine_leaves_the_routine_alone() {
    let p = pair_with_runner().await;
    person(&p.b, &p.bot_b, "remind me").await;
    let cb = reads(&p.b, &p.bot_b, "remind me").await;
    let args = serde_json::json!({"prompt": "say the reminder", "title": "Reminder", "bindToCurrentThread": true, "clientRequestId": "k",
        "schedule": {"type": "interval", "everyMs": 86400000}});
    let made =
        p.b.host
            .mcp()
            .schedule_create(&cb, serde_json::from_value(args).unwrap())
            .await;
    let task = unwrap_ok(made)["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    let has_place = || {
        std::fs::read_to_string(p.b._dir.path().join("bot-exchanges.json")).is_ok_and(|text| {
            text.contains(&format!("routine:{task}"))
                || text.contains(&format!("routine-now:{task}"))
        })
    };
    assert!(!has_place());
    let lower = goat2_contracts::ThreadChanged {
        runtime_mode: Some(RuntimeMode::Auto),
        ..Default::default()
    };
    p.a.host
        .append(&p.bot_a, vec![LogEvent::ThreadChanged(Box::new(lower))])
        .unwrap();
    person(&p.a, &p.bot_a, "look at the routines").await;
    let ca = reads(&p.a, &p.bot_a, "look at the routines").await;
    let args =
        serde_json::json!({"host": "peer-b", "scheduledTaskId": task, "prompt": "something else"});
    let changed = (p.a.host.mcp())
        .surface_remote(&ca, "schedule.update", &args)
        .await
        .unwrap();
    assert!(
        matches!(changed, SurfaceResult::Error { .. }),
        "{changed:?}"
    );
    assert!(
        !has_place(),
        "a refused call moved the person's routine into the exchange of another machine"
    );
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}

/// A wait by thread on another machine brings the result once.
#[tokio::test]
async fn a_remote_wait_by_thread_brings_the_result_once() {
    let p = pair().await;
    person(&p.a, &p.bot_a, "what does it cost").await;
    let ca = reads(&p.a, &p.bot_a, "what does it cost").await;
    unwrap_ok(send(&p.a, &ca, ("peer-b", &p.bot_b), "look up the price").await);
    reads(&p.b, &p.bot_b, "look up the price").await;
    let args = serde_json::json!({"threadId": p.bot_b, "host": "peer-b", "returnReply": true});
    let mcp = p.a.host.mcp();
    let (waited, ()) = tokio::join!(
        mcp.thread_wait(&ca, serde_json::from_value(args).unwrap()),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await; // discipline-allow: test-fixed-sleep gives the wait time to begin; nothing is read back after it
            assert!(p.b.fake.finish_turn(&p.bot_b, "It costs 42."));
        }
    );
    let told = format!("{waited:?}").contains("It costs 42.");
    tokio::time::sleep(Duration::from_secs(4)).await; // discipline-allow: test-fixed-sleep the assertion is that nothing follows in this window
    let woken = inputs_with(&p.a, &p.bot_a, "It costs 42.");
    assert_eq!(usize::from(told) + woken, 1, "told {told}, woken {woken}");
    p.a.host.shutdown().await;
    p.b.host.shutdown().await;
}
