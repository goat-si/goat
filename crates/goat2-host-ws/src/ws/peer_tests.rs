// The peer router (R-D S13; owner and lane E conditions, 2026-11-30).
#[path = "peer_relay_s3_tests.rs"] mod peer_relay_s3_tests;
use super::*;
use crate::ws::peer::{Peer, PeerAccess, PeerCapability, PEER_CARDS_PATH, PEER_THREAD_PATH, peer_io, peer_router, serve_peers};
use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type PeerSocket = WebSocketStream<tokio::io::DuplexStream>;

fn members(nodes: &[&str]) -> BTreeSet<String> {
    nodes.iter().map(|n| (*n).to_owned()).collect()
}

/// A peer router serving this fake host, fed streams through the returned sender (as Pen deliveries would be).
fn serve(host: &Arc<Fake>, access: &Arc<PeerAccess>) -> mpsc::Sender<(crate::ws::peer::PeerIo, Peer)> {
    let (tx, rx) = mpsc::channel(8);
    let router = peer_router(host.clone(), access.clone(), WsOptions::default());
    tokio::spawn(serve_peers(rx, router));
    tx
}

/// Connect as `node` over an in-memory stream to `path`.
async fn dial(
    streams: &mpsc::Sender<(crate::ws::peer::PeerIo, Peer)>,
    node: &str,
    path: &str,
) -> Result<PeerSocket, tokio_tungstenite::tungstenite::Error> {
    let (client, server) = tokio::io::duplex(1 << 16);
    streams
        .send((peer_io(Vec::new(), server), Peer { node_id: node.into(), name: node.into() }))
        .await
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://peer{path}"), client).await?;
    // every peer stream opens with this host's mesh_hello, exactly once
    let hello = next_frame(&mut ws).await.expect("mesh_hello first");
    assert_eq!(hello["type"], "mesh_hello", "{hello}");
    assert_eq!(hello["machine"]["nodeId"], "this-host");
    assert_eq!(hello["hello"]["protocolVersion"], crate::ws::peer::MESH_PROTOCOL);
    if path == PEER_THREAD_PATH {
        assert!(hello["hello"]["capabilities"].as_array().unwrap().iter().any(|c| c == "ui_thread_view/1"));
    }
    Ok(ws)
}

/// The next text frame (None once the stream ends); the peer stream's pings are answered and
/// skipped ([crate::ws::test_ping]).
async fn next_frame(ws: &mut PeerSocket) -> Option<Value> {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("a frame within 5 s")?;
        let frame: Value = match msg {
            Ok(ClientMessage::Text(t)) => serde_json::from_str(&t).unwrap(),
            _ => return None,
        };
        if !test_ping::answered_ping(ws, &frame).await {
            return Some(frame);
        }
    }
}

struct ThreadPeerHost {
    inner: Arc<Fake>,
    binding: std::sync::Mutex<Option<String>>,
}

#[async_trait::async_trait]
impl WsHost for ThreadPeerHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_attention(self.inner.as_ref()) }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_host_status(self.inner.as_ref()) }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> { WsHost::watch_settings(self.inner.as_ref()) }

    fn watch_project_clones(&self) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> { WsHost::watch_project_clones(self.inner.as_ref()) }

    fn watch_projects(&self) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> { WsHost::watch_projects(self.inner.as_ref()) }

    fn thread_child_machines(&self, _thread_id: &ThreadId, devices: &[String]) -> Vec<Value> {
        devices
            .iter()
            .filter(|d| *d == "device-c")
            .map(|_| json!({"machine": {"nodeId": "device-c", "name": "cc-02"}, "at": "2026-12-05T00:00:00Z"}))
            .collect()
    }
    fn ui_token(&self) -> String {
        self.inner.ui_token()
    }
    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        self.inner.store()
    }
    fn bots(&self) -> Vec<crate::api::BotProfile> {
        self.inner.bots()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.inner.watch_cards()
    }
    fn watch_thread(
        &self,
        id: &ThreadId,
    ) -> (
        broadcast::Receiver<ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        self.inner.watch_thread(id)
    }
    fn live_streams(&self, id: &ThreadId, streams: &[u64]) -> std::collections::HashSet<u64> {
        self.inner.live_streams(id, streams)
    }
    fn running_items(&self, id: &ThreadId) -> Vec<Arc<TurnItem>> {
        self.inner.running_items(id)
    }
    fn item_is_running(&self, id: &ThreadId, item: &Arc<TurnItem>) -> bool {
        self.inner.item_is_running(id, item)
    }
    fn prompt_suggestion(&self, id: &ThreadId) -> Option<goat2_contracts::PromptSuggestion> {
        self.inner.prompt_suggestion(id)
    }
    async fn command(&self, command: crate::api::Command) -> crate::api::CommandReply {
        self.inner.command(command).await
    }
    fn this_machine(&self) -> Option<MachineRef> {
        self.inner.this_machine()
    }
    fn peer_device_id(&self, node: &str) -> Option<String> {
        (node == "p")
            .then(|| self.binding.lock().unwrap().clone())
            .flatten()
    }
}

/// #7088: a viewer from before the suggestion frame ends its relay on a type it does not know, so only one that asked
/// gets it.
#[tokio::test]
async fn a_peer_gets_the_next_prompt_only_after_it_asked() {
    let (_dir, inner, _url) = setup().await;
    let suggestion: goat2_contracts::PromptSuggestion = serde_json::from_value(
        json!({"text": "Run the tests", "sourceRunId": "r1", "generatedAt": "2026-12-28T00:00:00Z"}),
    )
    .unwrap();
    *inner.suggestion.lock().unwrap() = Some(suggestion.clone());
    let host = Arc::new(ThreadPeerHost {
        inner: inner.clone(),
        binding: std::sync::Mutex::new(Some("device-p".into())),
    });
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let (streams, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(rx, peer_router(host, access, WsOptions::default())));
    let subscribe = json!({"type":"subscribe_thread","subId":"s","threadId":"t"}).to_string();
    for asks in [false, true] {
        let mut ws = dial(&streams, "p", PEER_THREAD_PATH).await.unwrap();
        if asks {
            let ask = json!({"type":"peer_prompt_suggestions"}).to_string();
            ws.send(ClientMessage::Text(ask.into())).await.unwrap();
        }
        ws.send(ClientMessage::Text(subscribe.clone().into())).await.unwrap();
        let mut types = Vec::new();
        let mut read_to = async |until: &str| loop {
            let message = tokio::time::timeout(Duration::from_secs(10), ws.next()).await;
            let ClientMessage::Text(text) = message.unwrap().unwrap().unwrap() else { continue };
            let frame: Value = serde_json::from_str(&text).unwrap();
            types.push(frame["type"].as_str().unwrap().to_owned());
            if types.last().is_some_and(|kind| kind == until) { return }
        };
        read_to("thread_caught_up").await;
        // A live change too, then a line that follows it.
        inner.lines.send(ThreadLive::PromptSuggestion(Some(Box::new(suggestion.clone())))).unwrap();
        let item: Arc<TurnItem> = running_item("after");
        *inner.running.lock().unwrap() = vec![item.clone()];
        inner.lines.send(ThreadLive::ItemStarted(item)).unwrap();
        read_to("item_started").await;
        inner.running.lock().unwrap().clear();
        assert_eq!(types.iter().any(|kind| kind == "prompt_suggestion"), asks, "{types:?}");
    }
}

#[tokio::test]
async fn peer_thread_requires_bound_membership_and_serves_local_replay_and_pages() {
    let (_dir, inner, url) = setup().await;
    let host = Arc::new(ThreadPeerHost {
        inner: inner.clone(),
        binding: std::sync::Mutex::new(None),
    });
    let access = PeerAccess::new("self");
    access.set_members(members(&["p", "unbound"]));
    let (streams, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(
        rx,
        peer_router(host.clone(), access.clone(), WsOptions::default()),
    ));
    assert!(dial(&streams, "p", PEER_THREAD_PATH).await.is_err());
    *host.binding.lock().unwrap() = Some("  ".into());
    assert!(dial(&streams, "p", PEER_THREAD_PATH).await.is_err());
    *host.binding.lock().unwrap() = Some("device-p".into());
    assert!(dial(&streams, "unbound", PEER_THREAD_PATH).await.is_err());
    assert!(dial(&streams, "stranger", PEER_THREAD_PATH).await.is_err());
    let http = url
        .replace("ws://", "http://")
        .replace("/ws", PEER_THREAD_PATH);
    assert_eq!(
        reqwest::Client::new()
            .get(http)
            .bearer_auth("secret")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    let mut ws = dial(&streams, "p", PEER_THREAD_PATH).await.unwrap();
    let id = ThreadId::from("t");
    let epoch = inner.store.thread_epoch(&id).unwrap();
    for _ in 0..3 {
        inner
            .store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
    }
    ws.send(ClientMessage::Text(json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":2}}).to_string().into())).await.unwrap();
    assert_eq!(next_frame(&mut ws).await.unwrap()["line"]["seq"], 3);
    assert_eq!(next_frame(&mut ws).await.unwrap()["line"]["seq"], 4);
    assert_eq!(
        next_frame(&mut ws).await.unwrap()["type"],
        "thread_caught_up"
    );
    assert_eq!(next_frame(&mut ws).await.unwrap()["text"], "hello");
    inner
        .lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("item"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 5,
            text: "!".into(),
        })
        .unwrap();
    assert_eq!(next_frame(&mut ws).await.unwrap()["offset"], 5);
    ws.send(ClientMessage::Text(
        json!({"type":"resync_item","subId":"s","itemId":"item"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(next_frame(&mut ws).await.unwrap()["text"], "hello!");
    ws.send(ClientMessage::Text(
        json!({"type":"read_page","reqId":"p","threadId":"t","before":5,"limit":2})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let page = next_frame(&mut ws).await.unwrap();
    assert_eq!(page["type"], "page");
    assert_eq!(page["hasMore"], true);
    assert!(page.get("machine").is_none());
    assert_eq!(page["epoch"], json!(epoch), "a peer page names its log");
    // A viewing machine passes a phone's maxBytes on: the owner keeps the newest lines that fit.
    let big = |n: usize| {
        super::replay_gap::make_sized_item("r", &format!("big_{n}"), "x".repeat(3_000))
    };
    inner.store.append(&id, (0..3).map(big).collect()).unwrap();
    for frame in [
        json!({"type":"read_page","reqId":"small","threadId":"t","before":100,"limit":50,"maxBytes":4096}),
        json!({"type":"history_backfill","reqId":"small","threadId":"t","fromSeq":1,"beforeSeq":100,"limit":50,"maxBytes":4096}),
    ] {
        ws.send(ClientMessage::Text(frame.to_string().into()))
            .await
            .unwrap();
        let answer = next_frame(&mut ws).await.unwrap();
        assert_eq!(answer["reqId"], "small", "{answer}");
        assert_eq!(answer["lines"].as_array().unwrap().len(), 1, "{frame}");
        assert_eq!(answer["lines"][0]["seq"], 7);
        assert_eq!(answer["hasMore"], true);
        assert_eq!(answer["epoch"], json!(epoch));
    }
    for frame in [
        json!({"type":"read_page","reqId":"bad","threadId":"t","before":5,"limit":0}),
        json!({"type":"read_page","reqId":"bad","threadId":"t","before":5,"limit":501}),
        json!({"type":"read_page","reqId":"bad","threadId":"t","before":5,"limit":1,"machine":{"nodeId":"other","name":"other"}}),
        json!({"type":"subscribe_thread","subId":"bad","threadId":"t","machine":{"nodeId":"other","name":"other"}}),
        json!({"type":"stop_thread","reqId":"bad","threadId":"t"}),
    ] {
        ws.send(ClientMessage::Text(frame.to_string().into()))
            .await
            .unwrap();
        let answer = next_frame(&mut ws).await.unwrap();
        assert_eq!(answer["code"], "bad_frame", "{frame} -> {answer}");
    }
    ws.send(ClientMessage::Text(
        json!({"type":"unsubscribe","subId":"s"}).to_string().into(),
    ))
    .await
    .unwrap();
    ws.send(ClientMessage::Text(
        json!({"type":"resync_item","subId":"s","itemId":"item"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    ws.send(ClientMessage::Text(
        json!({"type":"read_page","reqId":"after","threadId":"t","before":5,"limit":1})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(next_frame(&mut ws).await.unwrap()["reqId"], "after");
    for i in 0..crate::ws::peer::MAX_PEER_SUBSCRIPTIONS {
        ws.send(ClientMessage::Text(
            json!({"type":"subscribe_thread","subId":format!("cap{i}"),"threadId":"missing"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        assert_eq!(
            next_frame(&mut ws).await.unwrap()["reason"],
            "thread_missing"
        );
    }
    ws.send(ClientMessage::Text(
        json!({"type":"subscribe_thread","subId":"overflow","threadId":"missing"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let refused = next_frame(&mut ws).await.unwrap();
    assert_eq!(refused["code"], "bad_frame");
    assert_eq!(refused["subId"], "overflow");
    ws.send(ClientMessage::Text(
        json!({"type":"subscribe_thread","subId":"cap0","threadId":"missing"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        next_frame(&mut ws).await.unwrap()["reason"],
        "thread_missing"
    );
    access.revoke_member("p");
    assert_eq!(next_frame(&mut ws).await, None);
    assert!(dial(&streams, "p", PEER_THREAD_PATH).await.is_err());
    access.clear_revocation("p");
    for role in [
        crate::ws::peer::PeerRole::Voter,
        crate::ws::peer::PeerRole::Worker,
    ] {
        // Narrow roles read cards only: transcripts need ReadThreads (full peers).
        access.set_member_role("p", role);
        assert!(dial(&streams, "p", PEER_THREAD_PATH).await.is_err());
    }
    access.set_member_role("p", crate::ws::peer::PeerRole::Peer);
    let mut changed = dial(&streams, "p", PEER_THREAD_PATH).await.unwrap();
    *host.binding.lock().unwrap() = Some("different-device".into());
    access.set_members(members(&["p"]));
    assert_eq!(next_frame(&mut changed).await, None);
}

/// P0 remote dispatch visible 2, final review P1: child_machines asks are answered only for a live
/// subscription, at most once per (subId, threadId) for the life of the connection (re-subscribing
/// never clears it), through the subscription's own capped queue, and past 64 pairs the ask is
/// refused with a typed error: repeated re-subscribe + ask without reading queues one answer, not one
/// per round.
#[tokio::test]
async fn child_machines_asks_are_answered_once_per_subscription_and_thread_and_capped() {
    assert!(
        crate::ws::peer::MESH_CAPABILITIES
            .contains(&crate::ws::peer::MESH_CAP_UI_THREAD_CHILD_MACHINES)
    );
    let (_dir, inner, _url) = setup().await;
    let host = Arc::new(ThreadPeerHost {
        inner: inner.clone(),
        binding: std::sync::Mutex::new(Some("device-p".into())),
    });
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let (streams, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(
        rx,
        peer_router(host.clone(), access.clone(), WsOptions::default()),
    ));
    let mut ws = dial(&streams, "p", PEER_THREAD_PATH).await.unwrap();
    let text = |value: Value| ClientMessage::Text(value.to_string().into());
    let ask = |thread: &str| {
        text(json!({"type":"child_machines","subId":"s","threadId":thread,"devices":["device-c"]}))
    };
    // Frames up to the page answering `req`: (answers, refusals, answer bytes) seen first.
    async fn tally(ws: &mut PeerSocket, req: &str) -> (usize, usize, usize) {
        let (mut answers, mut refusals, mut bytes) = (0, 0, 0);
        loop {
            let frame = next_frame(ws).await.expect("stream open");
            if frame["type"] == "thread_child_machines" {
                assert_eq!(frame["subId"], "s");
                assert_eq!(frame["machines"][0]["machine"]["nodeId"], "device-c");
                answers += 1;
                bytes += frame.to_string().len();
            }
            if frame["type"] == "error" && frame["code"] == "too_many_child_machine_asks" {
                refusals += 1;
            }
            if frame["type"] == "page" && frame["reqId"] == req {
                return (answers, refusals, bytes);
            }
        }
    }
    let barrier = |req: &str| {
        text(json!({"type":"read_page","reqId":req,"threadId":"t","before":2,"limit":1}))
    };
    let subscribe = || text(json!({"type":"subscribe_thread","subId":"s","threadId":"t"}));

    // No subscription: no answer.
    for _ in 0..3 {
        ws.send(ask("t")).await.unwrap();
    }
    ws.send(barrier("none")).await.unwrap();
    assert_eq!(tally(&mut ws, "none").await.0, 0, "no subscription");

    // 200 rounds of re-subscribe + ask, nothing read in between: at most one answer is ever queued
    // for (s, t) (the first; it goes out only if its subscription is still the current one when
    // written, and a replaced subscription's frames are dropped unsent).
    for _ in 0..200 {
        ws.send(subscribe()).await.unwrap();
        ws.send(ask("t")).await.unwrap();
    }
    ws.send(barrier("rounds")).await.unwrap();
    let (answers, refusals, bytes) = tally(&mut ws, "rounds").await;
    assert!(answers <= 1, "{answers} answers for (s, t) over 200 re-subscribes");
    assert_eq!(refusals, 0);
    assert!(bytes < 1024, "{bytes} bytes of answers");

    // Unsubscribe and subscribe again: (s, t) stays answered.
    ws.send(text(json!({"type":"unsubscribe","subId":"s"}))).await.unwrap();
    ws.send(subscribe()).await.unwrap();
    ws.send(ask("t")).await.unwrap();
    ws.send(barrier("again")).await.unwrap();
    assert_eq!(tally(&mut ws, "again").await.0, 0, "never cleared");

    // 63 more threads fill the 64 pairs; the next ones are refused with a typed error.
    for i in 0..70 {
        ws.send(ask(&format!("t{i}"))).await.unwrap();
    }
    ws.send(barrier("cap")).await.unwrap();
    let (answers, refusals, _) = tally(&mut ws, "cap").await;
    assert_eq!((answers, refusals), (63, 7), "64 pairs in all, then refused");

    // An ask naming more than 64 devices is no ask.
    let many: Vec<String> = (0..65).map(|i| format!("d{i}")).collect();
    ws.send(text(json!({"type":"child_machines","subId":"s","threadId":"u","devices":many}))).await.unwrap();
    ws.send(barrier("many")).await.unwrap();
    let tallied = tally(&mut ws, "many").await;
    assert_eq!((tallied.0, tallied.1), (0, 0));
}

/// A member reads this host's own cards; includeRemote is forced off, so remote cards never travel two hops.
#[tokio::test]
async fn a_member_reads_this_hosts_own_cards_only() {
    let (_dir, host, url) = setup().await;
    let _ = url;
    let hub = goat2_mesh::remote::RemoteCards::new(NonZeroUsize::new(10).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut m = hub.attach(serde_json::from_value(json!({"nodeId":"other","name":"other"})).unwrap()).unwrap();
    m.apply(|p| {
        let mut c: ThreadCard = serde_json::from_str(include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json")).unwrap();
        c.id = ThreadId::from("remote");
        let mut out = p.changed(c);
        out.extend(p.caught_up(Epoch::new("e"), 1));
        (out, ())
    });
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let streams = serve(&host, &access);
    let mut ws = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
    ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"c","includeRemote":true}).to_string().into()))
        .await
        .unwrap();
    let card = next_frame(&mut ws).await.unwrap();
    assert_eq!((card["type"].as_str(), card["card"]["id"].as_str()), (Some("card_changed"), Some("t")));
    assert!(card["card"].get("machine").is_none());
    let caught_up = next_frame(&mut ws).await.unwrap();
    assert_eq!(caught_up["type"], "cards_caught_up");
    assert!(caught_up["cursor"].get("remotes").is_none(), "{caught_up}");
}

/// The peer router refuses every UI frame (commands, thread streams, terminals...) and has no /ws.
#[tokio::test]
async fn the_peer_router_refuses_ui_frames_and_has_no_ui_route() {
    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let streams = serve(&host, &access);
    assert!(dial(&streams, "p", "/ws").await.is_err(), "no UI route on the peer router");
    let mut ws = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
    for frame in [
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        json!({"type":"stop_thread","reqId":"1","threadId":"t"}),
        json!({"type":"read_page","reqId":"2","threadId":"t","before":10,"limit":5}),
        json!({"type":"subscribe_fleet","subId":"f"}),
    ] {
        ws.send(ClientMessage::Text(frame.to_string().into())).await.unwrap();
        let answer = next_frame(&mut ws).await.unwrap();
        assert_eq!(
            (answer["type"].as_str(), answer["code"].as_str()),
            (Some("error"), Some("bad_frame")),
            "{frame} -> {answer}"
        );
    }
}

/// The UI listener has no peer route.
#[tokio::test]
async fn the_ui_listener_has_no_peer_route() {
    let (_dir, _host, url) = setup().await;
    let http = url.replace("ws://", "http://").replace("/ws", PEER_CARDS_PATH);
    let status = reqwest::Client::new()
        .get(http)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, 404);
}

/// This host itself and a node that is not a member are refused; a member that leaves loses its open stream.
#[tokio::test]
async fn only_current_members_are_served_and_a_leaver_is_cut_off() {
    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    assert!(!access.peer_may("self", PeerCapability::ReadCards));
    assert!(!access.peer_may("stranger", PeerCapability::ReadCards));
    let streams = serve(&host, &access);
    assert!(dial(&streams, "self", PEER_CARDS_PATH).await.is_err());
    assert!(dial(&streams, "stranger", PEER_CARDS_PATH).await.is_err());
    let mut ws = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
    ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"c"}).to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_frame(&mut ws).await.unwrap()["type"], "card_changed");
    assert_eq!(next_frame(&mut ws).await.unwrap()["type"], "cards_caught_up");
    access.set_members(members(&["self"]));
    assert_eq!(next_frame(&mut ws).await, None, "the stream closes when its node leaves");
}

/// The bytes the proof read past line 3 come first, then the stream.
#[tokio::test]
async fn a_peer_stream_reads_the_proofs_leftover_bytes_first() {
    let (mut a, b) = tokio::io::duplex(64);
    let mut io = peer_io(b"GET ".to_vec(), b);
    a.write_all(b"/x").await.unwrap();
    drop(a);
    let mut got = String::new();
    io.read_to_string(&mut got).await.unwrap();
    assert_eq!(got, "GET /x");
}

/// Lane E P2 on 190566ffbf: one peer stream holds at most MAX_PEER_SUBSCRIPTIONS card subscriptions; re-using a
/// subscription id replaces it.
#[tokio::test]
async fn a_peer_stream_holds_a_bounded_number_of_card_subscriptions() {
    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let streams = serve(&host, &access);
    let mut ws = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
    let max = crate::ws::peer::MAX_PEER_SUBSCRIPTIONS;
    for i in 0..max {
        ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":format!("c{i}")}).to_string().into()))
            .await
            .unwrap();
        assert_eq!(next_frame(&mut ws).await.unwrap()["type"], "card_changed");
        assert_eq!(next_frame(&mut ws).await.unwrap()["type"], "cards_caught_up");
    }
    ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"one-more"}).to_string().into()))
        .await
        .unwrap();
    let refused = next_frame(&mut ws).await.unwrap();
    assert_eq!((refused["type"].as_str(), refused["subId"].as_str()), (Some("error"), Some("one-more")), "{refused}");
    ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"c0"}).to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_frame(&mut ws).await.unwrap()["type"], "card_changed", "the same id replaces its subscription");
}

/// Review of 680b7738955, P1: when the service run that admitted a stream ends (this host left its mesh, joined
/// another, or stops), its streams close even though axum runs each in its own task.
#[tokio::test]
async fn ending_the_run_closes_every_stream_it_admitted() {
    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["p", "q"]));
    let streams = serve(&host, &access);
    let mut p = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
    let mut q = dial(&streams, "q", PEER_CARDS_PATH).await.unwrap();
    for ws in [&mut p, &mut q] {
        ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"c"}).to_string().into()))
            .await
            .unwrap();
        assert_eq!(next_frame(ws).await.unwrap()["type"], "card_changed");
        assert_eq!(next_frame(ws).await.unwrap()["type"], "cards_caught_up");
    }
    access.close_all();
    assert_eq!(next_frame(&mut p).await, None);
    assert_eq!(next_frame(&mut q).await, None);
}

/// The UI socket never carries mesh_hello: its first cards frame is a card, as before.
#[tokio::test]
async fn the_ui_socket_never_sends_mesh_hello() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let first = read(&mut ws).await;
    assert_eq!(first["type"], "card_changed", "{first}");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
}

/// C5-28 on the peer router: its frames take the same queue path as the UI connection's, so a card frame over the
/// cap is refused with payload_too_large for its subId and later cards still go out. Default options: the refusal
/// comes before the queue's overflow drop, and the over-cap update is not in the store (review r1 P1).
#[tokio::test]
async fn a_peer_card_frame_over_the_cap_is_refused_and_cards_go_on() {
    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let streams = serve(&host, &access);
    let mut ws = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
    ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"c"}).to_string().into()))
        .await
        .unwrap();
    while next_frame(&mut ws).await.unwrap()["type"] != "cards_caught_up" {}
    let mut huge = retitle(&host, "t", "first");
    huge.title = "x".repeat(limits::HOST_FRAME_MAX_BYTES);
    host.cards.send(CardUpdate::Changed(Arc::new(huge))).unwrap();
    async fn error_or_card(ws: &mut PeerSocket) -> Value {
        loop {
            let frame = next_frame(ws).await.unwrap();
            if frame["type"] == "error" || frame["type"] == "card_changed" {
                return frame;
            }
        }
    }
    assert_eq!(error_or_card(&mut ws).await, over_cap_error("c"));
    let next = retitle(&host, "t", "second");
    host.cards.send(CardUpdate::Changed(Arc::new(next))).unwrap();
    let frame = error_or_card(&mut ws).await;
    assert_eq!(
        (&frame["type"], &frame["subId"], &frame["card"]["title"]),
        (&json!("card_changed"), &json!("c"), &json!("second"))
    );
}

/// Bridge #1: `/mesh/host_status` serves mesh_hello + live PeerHostStatus only to current members,
/// refuses self and non-members, and is absent (404) on the UI listener.
#[tokio::test]
async fn peer_host_status_serves_members_only_and_is_absent_on_ui_listener() {
    let (_dir, host, url) = setup().await;
    let http = url
        .replace("ws://", "http://")
        .replace("/ws", crate::ws::peer::PEER_HOST_STATUS_PATH);
    let ui_status = reqwest::Client::new()
        .get(http)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(ui_status, 404);

    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    assert!(!access.peer_may("self", PeerCapability::ReadHostStatus));
    assert!(!access.peer_may("stranger", PeerCapability::ReadHostStatus));
    assert!(access.peer_may("p", PeerCapability::ReadHostStatus));
    let streams = serve(&host, &access);
    assert!(
        dial(&streams, "self", crate::ws::peer::PEER_HOST_STATUS_PATH)
            .await
            .is_err()
    );
    assert!(
        dial(&streams, "stranger", crate::ws::peer::PEER_HOST_STATUS_PATH)
            .await
            .is_err()
    );
    let mut ws = dial(&streams, "p", crate::ws::peer::PEER_HOST_STATUS_PATH)
        .await
        .unwrap();
    let status = next_frame(&mut ws).await.expect("PeerHostStatus frame");
    assert_eq!(status["machine"]["nodeId"], "this-host", "{status}");
    assert!(status["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "host_status"));
    assert_eq!(next_frame(&mut ws).await, None, "stream closes after status");

    // P1-4 regression: unrelated member churn must not cancel MeshHello or PeerHostStatus.
    access.set_members(members(&["self", "p", "other"]));
    let mut ws2 = dial(&streams, "p", crate::ws::peer::PEER_HOST_STATUS_PATH)
        .await
        .unwrap();
    access.set_members(members(&["self", "p"]));
    let status2 = next_frame(&mut ws2)
        .await
        .expect("PeerHostStatus frame after unrelated churn");
    assert_eq!(status2["machine"]["nodeId"], "this-host", "{status2}");
}

/// Pen fleet usage RPC: `/mesh/usage` serves mesh_hello + PeerHostUsage only to current members,
/// refuses self and non-members, and is absent (404) on the UI listener.
#[tokio::test]
async fn peer_usage_serves_members_only_and_is_absent_on_ui_listener() {
    let (_dir, host, url) = setup().await;
    let http = url
        .replace("ws://", "http://")
        .replace("/ws", crate::ws::peer::PEER_USAGE_PATH);
    let ui_status = reqwest::Client::new()
        .get(http)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(ui_status, 404);

    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    assert!(!access.peer_may("self", PeerCapability::ReadUsage));
    assert!(!access.peer_may("stranger", PeerCapability::ReadUsage));
    assert!(access.peer_may("p", PeerCapability::ReadUsage));
    let streams = serve(&host, &access);
    assert!(
        dial(&streams, "self", crate::ws::peer::PEER_USAGE_PATH)
            .await
            .is_err()
    );
    assert!(
        dial(&streams, "stranger", crate::ws::peer::PEER_USAGE_PATH)
            .await
            .is_err()
    );
    let mut ws = dial(&streams, "p", crate::ws::peer::PEER_USAGE_PATH)
        .await
        .unwrap();
    let usage = next_frame(&mut ws).await.expect("PeerHostUsage frame");
    assert_eq!(usage["machine"]["nodeId"], "this-host", "{usage}");
    assert!(usage["snapshot"]["quarter90d"].is_object(), "{usage}");
    assert_eq!(next_frame(&mut ws).await, None, "stream closes after usage");
}

#[test]
fn peer_may_enforces_role_matrix_revocation_and_drain_state_fail_closed() {
    use crate::ws::peer::PeerRole;
    use goat2_fleet::admission::DrainState;
    use std::collections::BTreeMap;

    let access = PeerAccess::new("self-node");
    access.set_members(members(&[
        "self-node",
        "peer-node",
        "voter-node",
        "worker-node",
        "phone-node",
    ]));
    access.set_member_roles(BTreeMap::from([
        ("voter-node".to_owned(), PeerRole::Voter),
        ("worker-node".to_owned(), PeerRole::Worker),
        ("phone-node".to_owned(), PeerRole::Phone),
    ]));

    assert_eq!(access.member_role("self-node"), None);
    assert_eq!(access.member_role("stranger"), None);
    assert_eq!(access.member_role("peer-node"), Some(PeerRole::Peer));
    assert_eq!(access.member_role("voter-node"), Some(PeerRole::Voter));
    assert_eq!(access.member_role("worker-node"), Some(PeerRole::Worker));
    assert_eq!(access.member_role("phone-node"), Some(PeerRole::Phone));

    let all_caps = [
        PeerCapability::ReadCards,
        PeerCapability::ReadHostStatus,
        PeerCapability::ReadUsage,
        PeerCapability::RemoteDispatch,
        PeerCapability::RemoteThreads,
        PeerCapability::MemorySync,
        PeerCapability::ControlRaft,
        PeerCapability::RemoteUpdate,
        PeerCapability::ReadThreads,
        PeerCapability::ControlThreads,
        PeerCapability::ManageThreads,
    ];

    // Self, non-member, and Phone are denied every capability.
    for node in ["self-node", "stranger", "phone-node"] {
        assert!(!access.peer_has_any_capability(node), "{node}");
        for cap in all_caps {
            assert!(!access.peer_may(node, cap), "{node} {cap:?}");
        }
    }

    // Active host role matrix.
    for cap in all_caps {
        assert!(access.peer_may("peer-node", cap), "peer {cap:?}");
    }
    assert!(access.peer_may("voter-node", PeerCapability::ReadCards));
    assert!(access.peer_may("voter-node", PeerCapability::ReadHostStatus));
    assert!(!access.peer_may("voter-node", PeerCapability::RemoteDispatch));
    assert!(!access.peer_may("voter-node", PeerCapability::RemoteThreads));
    assert!(!access.peer_may("voter-node", PeerCapability::MemorySync));
    assert!(access.peer_may("voter-node", PeerCapability::ControlRaft));
    assert!(!access.peer_may("voter-node", PeerCapability::ReadUsage));
    assert!(!access.peer_may("voter-node", PeerCapability::RemoteUpdate));
    assert!(!access.peer_may("voter-node", PeerCapability::ReadThreads));
    assert!(!access.peer_may("voter-node", PeerCapability::ControlThreads));
    assert!(!access.peer_may("voter-node", PeerCapability::ManageThreads));

    assert!(access.peer_may("worker-node", PeerCapability::ReadCards));
    assert!(access.peer_may("worker-node", PeerCapability::ReadHostStatus));
    assert!(access.peer_may("worker-node", PeerCapability::RemoteDispatch));
    assert!(!access.peer_may("worker-node", PeerCapability::RemoteThreads));
    assert!(!access.peer_may("worker-node", PeerCapability::MemorySync));
    assert!(!access.peer_may("worker-node", PeerCapability::ControlRaft));
    assert!(!access.peer_may("worker-node", PeerCapability::ReadUsage));
    assert!(!access.peer_may("worker-node", PeerCapability::RemoteUpdate));
    assert!(!access.peer_may("worker-node", PeerCapability::ReadThreads));
    assert!(!access.peer_may("worker-node", PeerCapability::ControlThreads));
    // Delete and archive of this machine's threads: owner-trusted full peers only (D-2026-12-03-B).
    assert!(!access.peer_may("worker-node", PeerCapability::ManageThreads));

    // Cordon / Draining / Drained update drain_state() without revoking stream-level RemoteDispatch
    // so open /mesh/rpc streams continue serving active runs and idempotent receipt replays.
    for state in [DrainState::Cordoned, DrainState::Draining, DrainState::Drained] {
        access.set_drain_state(state);
        assert_eq!(access.drain_state(), state);
        assert!(access.peer_may("peer-node", PeerCapability::ReadCards));
        assert!(access.peer_may("peer-node", PeerCapability::ReadHostStatus));
        assert!(access.peer_may("peer-node", PeerCapability::MemorySync));
        assert!(access.peer_may("peer-node", PeerCapability::RemoteDispatch));

        assert!(access.peer_may("worker-node", PeerCapability::ReadCards));
        assert!(access.peer_may("worker-node", PeerCapability::ReadHostStatus));
        assert!(access.peer_may("worker-node", PeerCapability::RemoteDispatch));
        assert!(!access.peer_may("worker-node", PeerCapability::MemorySync));

        assert!(access.peer_may("voter-node", PeerCapability::ReadCards));
        assert!(access.peer_may("voter-node", PeerCapability::ReadHostStatus));
        assert!(!access.peer_may("voter-node", PeerCapability::RemoteDispatch));
        // Draining never takes the control plane or usage reads away.
        assert!(access.peer_may("peer-node", PeerCapability::ControlRaft));
        assert!(access.peer_may("peer-node", PeerCapability::ReadUsage));
        assert!(access.peer_may("voter-node", PeerCapability::ControlRaft));
    }

    // Returning to Active keeps RemoteDispatch allowed.
    access.set_drain_state(DrainState::Active);
    assert_eq!(access.drain_state(), DrainState::Active);
    assert!(access.peer_may("peer-node", PeerCapability::RemoteDispatch));
    assert!(access.peer_may("worker-node", PeerCapability::RemoteDispatch));

    // Revocation fails closed for all capabilities until cleared.
    access.revoke_member("peer-node");
    assert!(access.is_revoked("peer-node"));
    assert!(!access.peer_has_any_capability("peer-node"));
    for cap in all_caps {
        assert!(!access.peer_may("peer-node", cap));
    }
    access.clear_revocation("peer-node");
    assert!(!access.is_revoked("peer-node"));
    assert!(access.peer_may("peer-node", PeerCapability::RemoteDispatch));
}

async fn dial_status_code(
    streams: &mpsc::Sender<(crate::ws::peer::PeerIo, Peer)>,
    node: &str,
    path: &str,
) -> Option<u16> {
    let (client, server) = tokio::io::duplex(1 << 16);
    streams
        .send((
            peer_io(Vec::new(), server),
            Peer {
                node_id: node.into(),
                name: node.into(),
            },
        ))
        .await
        .unwrap();
    match tokio_tungstenite::client_async(format!("ws://peer{path}"), client).await {
        Ok(_) => None,
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Some(resp.status().as_u16()),
        Err(_) => Some(0),
    }
}

#[tokio::test]
async fn live_peer_streams_enforce_roles_cordon_and_revocation() {
    use crate::ws::peer::{
        PEER_HOST_STATUS_PATH, PEER_MEMORY_PATH, PEER_MUX_PATH, PEER_RPC_PATH, PeerRole,
    };
    use goat2_fleet::admission::DrainState;

    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "peer", "voter", "worker", "phone"]));
    access.set_member_role("voter", PeerRole::Voter);
    access.set_member_role("worker", PeerRole::Worker);
    access.set_member_role("phone", PeerRole::Phone);
    let streams = serve(&host, &access);

    // Voter can read cards and host_status, but receives 403 on /mesh/rpc and /mesh/memory.
    let mut voter_cards = dial(&streams, "voter", PEER_CARDS_PATH).await.unwrap();
    voter_cards
        .send(ClientMessage::Text(
            json!({"type":"subscribe_cards","subId":"v"}).to_string().into(),
        ))
        .await
        .unwrap();
    assert_eq!(next_frame(&mut voter_cards).await.unwrap()["type"], "card_changed");
    assert_eq!(
        next_frame(&mut voter_cards).await.unwrap()["type"],
        "cards_caught_up"
    );

    let mut voter_status = dial(&streams, "voter", PEER_HOST_STATUS_PATH).await.unwrap();
    let st = next_frame(&mut voter_status).await.expect("status");
    // Unbound PeerAccess without an explicit drain_state omits drainState rather than fabricating "active".
    assert!(st.get("drainState").is_none(), "{st}");

    assert_eq!(dial_status_code(&streams, "voter", PEER_RPC_PATH).await, Some(403));
    assert_eq!(dial_status_code(&streams, "voter", PEER_MEMORY_PATH).await, Some(403));

    // Phone receives 403 on every peer route.
    for path in [
        PEER_CARDS_PATH,
        PEER_HOST_STATUS_PATH,
        PEER_MUX_PATH,
        PEER_RPC_PATH,
        PEER_MEMORY_PATH,
    ] {
        assert_eq!(
            dial_status_code(&streams, "phone", path).await,
            Some(403),
            "phone on {path}"
        );
    }

    // Cordoning updates /mesh/host_status drainState = "cordoned" while keeping open /mesh/rpc
    // streams alive so running work and receipt replays are never cut off.
    let mut peer_rpc = dial(&streams, "peer", PEER_RPC_PATH).await.unwrap();
    access.set_drain_state(DrainState::Cordoned);

    let mut cordoned_status = dial(&streams, "peer", PEER_HOST_STATUS_PATH).await.unwrap();
    let cst = next_frame(&mut cordoned_status).await.expect("cordoned status");
    assert_eq!(cst["drainState"], "cordoned");

    // Existing /mesh/rpc stream stays open while cordoned and can still answer RPC frames.
    peer_rpc
        .send(ClientMessage::Text(
            json!({
                "reqId": "status-while-cordoned",
                "body": {
                    "op": "status_thread",
                    "callerThreadId": "thr_caller",
                    "threadId": "thr_missing"
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let rpc_reply = next_frame(&mut peer_rpc)
        .await
        .expect("open /mesh/rpc stream must stay alive while cordoned");
    assert_eq!(rpc_reply["reqId"], "status-while-cordoned");
    drop(peer_rpc);

    // Role demotion and member revocation still immediately close open /mesh/rpc streams.
    access.set_drain_state(DrainState::Active);
    let mut worker_rpc = dial(&streams, "worker", PEER_RPC_PATH).await.unwrap();
    access.set_member_role("worker", PeerRole::Voter);
    assert_eq!(
        next_frame(&mut worker_rpc).await,
        None,
        "demoting worker to voter closes open /mesh/rpc stream immediately"
    );
    assert_eq!(
        dial_status_code(&streams, "worker", PEER_RPC_PATH).await,
        Some(403),
        "demoted voter refused on new /mesh/rpc dial"
    );

    let mut peer_rpc_2 = dial(&streams, "peer", PEER_RPC_PATH).await.unwrap();
    access.revoke_member("peer");
    assert_eq!(
        next_frame(&mut peer_rpc_2).await,
        None,
        "revoking peer closes open /mesh/rpc stream immediately"
    );
    assert_eq!(
        dial_status_code(&streams, "peer", PEER_CARDS_PATH).await,
        Some(403)
    );
    assert_eq!(
        dial_status_code(&streams, "peer", PEER_RPC_PATH).await,
        Some(403)
    );
}

/// Persistent `/mesh/mux`: serves multiple sequential & concurrent HostStatus/Ping requests on ONE
/// WebSocket stream with matching reqIds, propagates authoritative drainState, rejects self/non-members
/// (403), is absent on UI (404), and closes immediately when membership is revoked.
#[tokio::test]
async fn peer_mux_multiplexes_requests_rejects_unauthorized_and_closes_on_revocation() {
    use crate::ws::peer::{MESH_CAP_MUX, PEER_MUX_PATH, PeerMuxOp, PeerMuxRequest, PeerMuxResponse};
    use goat2_fleet::admission::DrainState;

    let (_dir, host, url) = setup().await;
    let http = url
        .replace("ws://", "http://")
        .replace("/ws", PEER_MUX_PATH);
    let ui_status = reqwest::Client::new()
        .get(http)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(ui_status, 404, "/mesh/mux must never be exposed on UI listener");

    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let streams = serve(&host, &access);

    // Self and non-member are rejected with HTTP 403.
    for bad in ["self", "stranger"] {
        let err = dial(&streams, bad, PEER_MUX_PATH)
            .await
            .expect_err("self/stranger must be rejected");
        match err {
            tokio_tungstenite::tungstenite::Error::Http(resp) => {
                assert_eq!(resp.status(), 403, "{bad} must get 403");
            }
            other => panic!("expected HTTP 403 for {bad}, got {other:?}"),
        }
    }

    // Open ONE persistent /mesh/mux stream.
    let mut ws = dial(&streams, "p", PEER_MUX_PATH).await.unwrap();

    // 1. Sequential requests over the same stream.
    for seq_id in ["seq-1", "seq-2"] {
        let req = PeerMuxRequest::new(seq_id.to_owned(), PeerMuxOp::HostStatus);
        ws.send(ClientMessage::Text(serde_json::to_string(&req).unwrap().into()))
            .await
            .unwrap();
        let frame = next_frame(&mut ws).await.expect("mux response");
        let resp: PeerMuxResponse = serde_json::from_value(frame).unwrap();
        assert_eq!(resp.req_id, seq_id);
        assert!(resp.ok, "{resp:?}");
        let status = resp.status.expect("host status");
        assert_eq!(status.machine.node_id, "this-host");
        assert!(status.capabilities.iter().any(|c| c == MESH_CAP_MUX));
    }

    // 1b. Authoritative drain_state updates are reflected live on /mesh/mux HostStatus.
    access.set_drain_state(DrainState::Cordoned);
    ws.send(ClientMessage::Text(
        serde_json::to_string(&PeerMuxRequest::new("drain-check".to_owned(), PeerMuxOp::HostStatus))
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    let drain_resp: PeerMuxResponse =
        serde_json::from_value(next_frame(&mut ws).await.expect("mux drain response")).unwrap();
    assert_eq!(drain_resp.req_id, "drain-check");
    assert!(drain_resp.ok);
    assert_eq!(
        drain_resp.status.expect("status").drain_state,
        Some(DrainState::Cordoned)
    );
    access.set_drain_state(DrainState::Active);

    // 1c. A status whose slow-changing part the asker holds comes back without it; a stale or
    // absent hash gets the whole status.
    let ask = |id: &str, hash: Option<String>| PeerMuxRequest {
        if_status_hash: hash,
        ..PeerMuxRequest::new(id, PeerMuxOp::HostStatus)
    };
    ws.send(ClientMessage::Text(serde_json::to_string(&ask("hash-1", None)).unwrap().into()))
        .await
        .unwrap();
    let full: PeerMuxResponse =
        serde_json::from_value(next_frame(&mut ws).await.expect("full status")).unwrap();
    let full_status = full.status.clone().expect("status");
    let hash = full.status_hash.clone().expect("a new host sends the status hash");
    assert_eq!(Some(hash.clone()), crate::ws::peer::peer_status_hash(&full_status));
    assert!(!full.status_unchanged);
    ws.send(ClientMessage::Text(
        serde_json::to_string(&ask("hash-2", Some(hash.clone()))).unwrap().into(),
    ))
    .await
    .unwrap();
    let light_frame = next_frame(&mut ws).await.expect("unchanged status");
    let light: PeerMuxResponse = serde_json::from_value(light_frame.clone()).unwrap();
    assert!(light.ok && light.status_unchanged, "{light:?}");
    assert_eq!(light.status_hash.as_deref(), Some(hash.as_str()));
    let light_status = light.status.expect("the changing part");
    assert!(light_status.capabilities.is_empty() && light_status.providers.is_empty());
    assert_eq!(light_status.machine.node_id, "this-host");
    assert!(
        light_frame.to_string().len() < serde_json::to_string(&full).unwrap().len(),
        "the unchanged answer is smaller"
    );
    let completed = light_status.with_stable_part_of(&full_status);
    assert_eq!(completed.capabilities, full_status.capabilities);
    ws.send(ClientMessage::Text(
        serde_json::to_string(&ask("hash-3", Some("0".repeat(64)))).unwrap().into(),
    ))
    .await
    .unwrap();
    let stale: PeerMuxResponse =
        serde_json::from_value(next_frame(&mut ws).await.expect("stale hash")).unwrap();
    assert!(!stale.status_unchanged);
    assert!(stale.status.expect("status").capabilities.iter().any(|c| c == MESH_CAP_MUX));

    // 2. Concurrent pipelined requests over the same stream (mix of HostStatus and Ping).
    let expected_ids = ["conc-1", "conc-2", "conc-3", "conc-4", "conc-ping"];
    for id in expected_ids {
        let op = if id == "conc-ping" {
            PeerMuxOp::Ping
        } else {
            PeerMuxOp::HostStatus
        };
        let req = PeerMuxRequest::new(id, op);
        ws.send(ClientMessage::Text(serde_json::to_string(&req).unwrap().into()))
            .await
            .unwrap();
    }
    let mut seen = BTreeSet::new();
    for _ in 0..expected_ids.len() {
        let frame = next_frame(&mut ws).await.expect("concurrent mux response");
        let resp: PeerMuxResponse = serde_json::from_value(frame).unwrap();
        assert!(resp.ok, "{resp:?}");
        if resp.req_id == "conc-ping" {
            assert!(resp.status.is_none());
        } else {
            assert_eq!(resp.status.expect("status").machine.node_id, "this-host");
        }
        assert!(seen.insert(resp.req_id), "duplicate req_id");
    }
    assert_eq!(
        seen,
        expected_ids.into_iter().map(str::to_owned).collect::<BTreeSet<_>>()
    );

    // 3. Unrelated member churn does NOT close the stream.
    access.set_members(members(&["self", "p", "other"]));
    ws.send(ClientMessage::Text(
        serde_json::to_string(&PeerMuxRequest::new("after-churn".to_owned(), PeerMuxOp::Ping))
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    let after_churn: PeerMuxResponse =
        serde_json::from_value(next_frame(&mut ws).await.expect("ping after churn")).unwrap();
    assert_eq!(after_churn.req_id, "after-churn");
    assert!(after_churn.ok);

    // 4. Revoking membership immediately closes the open /mesh/mux stream.
    access.set_members(members(&["self"]));
    assert_eq!(
        next_frame(&mut ws).await,
        None,
        "revoking membership must immediately close /mesh/mux"
    );
}

/// `/mesh/search` is absent on the UI listener, enforces PeerCapability::SearchThreads, and always
/// answers from the local SearchIndex only without recursively fanning out to other peers.
#[tokio::test]
async fn peer_search_serves_authorized_members_local_only_and_prevents_fanout_loops() {
    use crate::search::federated::{
        PeerDescriptor, PeerSearchClient, PeerSearchError, PeerSearchOutput, PeerSearchRequest,
        PeerSearchResponse,
    };
    use crate::search::{SearchIndex, SearchMatch, SearchRequest, SearchResults};
    use goat2_contracts::{ThreadSearchSource, ThreadStatus};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SpyPeerSearchClient {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl PeerSearchClient for SpyPeerSearchClient {
        fn connected_peers(&self) -> Vec<PeerDescriptor> {
            vec![PeerDescriptor {
                peer_id: "remote-peer-2".into(),
                device_id: "dev-remote-2".into(),
                name: "Remote Two".into(),
            }]
        }

        async fn search_peer(
            &self,
            peer: &PeerDescriptor,
            _req: SearchRequest,
        ) -> Result<PeerSearchOutput, PeerSearchError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(PeerSearchOutput {
                peer_id: peer.peer_id.clone(),
                device_id: peer.device_id.clone(),
                host_name: None,
                results: SearchResults {
                    matches: vec![SearchMatch {
                        thread_id: ThreadId::from("remote-only-thread"),
                        project_id: None,
                        title: "test remote hit".into(),
                        status: ThreadStatus::Idle,
                        updated_at: "2026-12-01T12:00:00Z".into(),
                        archived: false,
                        source: ThreadSearchSource::Title,
                        snippet: "test remote hit".into(),
                        message_id: None,
                        message_created_at: None,
                        run_id: None,
                        host: None,
                        host_name: None,
                        kind: None,
                        side_chat: None,
                        context: None,
                    }],
                    total: 1,
                    truncated: false,
                    next_offset: None,
                    index_complete: true,
                    progress: None,
                    peer_warnings: Vec::new(),
                    unavailable_hosts: Vec::new(),
                    local_only: false,
                },
            })
        }
    }

    let (dir, host, url) = setup().await;

    // UI listener must not expose /mesh/search.
    let http = url
        .replace("ws://", "http://")
        .replace("/ws", crate::ws::peer::PEER_SEARCH_PATH);
    let ui_status = reqwest::Client::new()
        .get(http)
        .bearer_auth("secret")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(ui_status, 404);

    // Seed local search index and attach a spy peer search client.
    let index = SearchIndex::open(dir.path()).unwrap();
    index.rebuild(host.store().as_ref()).unwrap();
    let spy_calls = Arc::new(AtomicUsize::new(0));
    index.set_peer_search(Arc::new(SpyPeerSearchClient {
        calls: spy_calls.clone(),
    }));
    *host.search.lock().unwrap() = Some(index);

    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    assert!(!access.peer_may("self", PeerCapability::SearchThreads));
    assert!(!access.peer_may("stranger", PeerCapability::SearchThreads));
    assert!(access.peer_may("p", PeerCapability::SearchThreads));

    let streams = serve(&host, &access);
    // Unauthorized callers (self and non-member) are denied.
    assert!(
        dial(&streams, "self", crate::ws::peer::PEER_SEARCH_PATH)
            .await
            .is_err()
    );
    assert!(
        dial(&streams, "stranger", crate::ws::peer::PEER_SEARCH_PATH)
            .await
            .is_err()
    );

    // Authorized member queries /mesh/search: gets local-only matches and never triggers peer fan-out.
    let mut ws = dial(&streams, "p", crate::ws::peer::PEER_SEARCH_PATH)
        .await
        .unwrap();
    let req = PeerSearchRequest {
        for_person: true,
        query: "test".into(),
        project_ids: None,
        include_archived: false,
        titles_only: false,
        kinds: None,
        exclude_side_chats: false,
        statuses: None,
        updated_after: None,
        updated_before: None,
        exclude: Vec::new(),
        limit: 20,
        ..PeerSearchRequest::default()
    };
    ws.send(ClientMessage::Text(
        serde_json::to_string(&req).unwrap().into(),
    ))
    .await
    .unwrap();

    let raw = next_frame(&mut ws).await.expect("PeerSearchResponse frame");
    let resp: PeerSearchResponse = serde_json::from_value(raw).unwrap();
    assert!(resp.ok, "{resp:?}");
    assert_eq!(resp.machine.as_ref().unwrap().node_id, "this-host");
    let payload = resp.results.unwrap();
    let peer_ids: Vec<&str> = payload
        .matches
        .iter()
        .map(|h| h.thread_id.as_str())
        .collect();
    assert_eq!(peer_ids, vec!["t"]);
    assert_eq!(
        spy_calls.load(Ordering::SeqCst),
        0,
        "peer endpoint must NEVER fan out recursively to other peers"
    );
    assert_eq!(
        next_frame(&mut ws).await,
        None,
        "peer search stream closes after returning response"
    );

    // By contrast, a UI `search_threads` frame on `/ws` DOES fan out to connected peers and
    // merges local + remote hits.
    let mut ui_ws = connect(&url).await;
    write(
        &mut ui_ws,
        json!({
            "type": "search_threads",
            "reqId": "fed-1",
            "clientRequestId": "fed-k1",
            "query": "test",
            "forPerson": true,
            "limit": 20
        }),
    )
    .await;
    let reply = read(&mut ui_ws).await;
    assert_eq!(reply["type"], "command_result", "{reply}");
    assert_eq!(reply["ok"], true, "{reply}");
    let matches = reply["value"]["searchThreads"]["matches"]
        .as_array()
        .unwrap();
    let ui_ids: Vec<&str> = matches
        .iter()
        .map(|m| m["threadId"].as_str().unwrap())
        .collect();
    assert!(ui_ids.contains(&"t"), "missing local thread: {ui_ids:?}");
    assert!(
        ui_ids.contains(&"remote-only-thread"),
        "missing federated peer thread: {ui_ids:?}"
    );
    let local_hit = matches.iter().find(|m| m["threadId"] == "t").unwrap();
    assert!(
        local_hit.get("host").is_none(),
        "local hit must not carry host: {local_hit}"
    );
    let remote_hit = matches
        .iter()
        .find(|m| m["threadId"] == "remote-only-thread")
        .unwrap();
    assert_eq!(
        remote_hit["host"], "dev-remote-2",
        "remote hit must carry peer device id as host: {remote_hit}"
    );
    assert_eq!(spy_calls.load(Ordering::SeqCst), 1);
}

/// End-to-end round-trip of `PenPeerSearchClient` against a real `peer_router` `/mesh/search`
/// endpoint, for a scoped request (W4-1 remote): the peer advertises `search_threads.scoped/1`,
/// resolves a `thread` root against its own cards, and refuses a root it does not have.
#[tokio::test]
async fn peer_search_resolves_a_scoped_root_on_its_own_cards() {
    use crate::search::SearchIndex;
    use crate::search::federated::{PeerSearchRequest, PeerSearchResponse};
    use goat2_contracts::ThreadSearchScope;

    let (dir, host, _url) = setup().await;
    let index = SearchIndex::open(dir.path()).unwrap();
    index.rebuild(host.store().as_ref()).unwrap();
    *host.search.lock().unwrap() = Some(index);
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let streams = serve(&host, &access);
    assert!(
        crate::ws::peer::MESH_CAPABILITIES.contains(&crate::ws::peer::MESH_CAP_SEARCH_THREADS_SCOPED),
        "the peer advertises the scoped search fields"
    );

    for (root, found) in [("t", Some(vec!["t"])), ("not-here", None)] {
        let mut ws = dial(&streams, "p", crate::ws::peer::PEER_SEARCH_PATH)
            .await
            .unwrap();
        let req = PeerSearchRequest {
        for_person: true,
            query: "test".into(),
            limit: 20,
            scope: Some(ThreadSearchScope::Thread),
            thread_id: Some(root.into()),
            hits_per_thread: 5,
            ..PeerSearchRequest::default()
        };
        ws.send(ClientMessage::Text(
            serde_json::to_string(&req).unwrap().into(),
        ))
        .await
        .unwrap();
        let raw = next_frame(&mut ws).await.expect("PeerSearchResponse frame");
        let resp: PeerSearchResponse = serde_json::from_value(raw).unwrap();
        match found {
            Some(ids) => {
                assert!(resp.ok, "{resp:?}");
                let got: Vec<String> = resp
                    .results
                    .unwrap()
                    .matches
                    .iter()
                    .map(|h| h.thread_id.as_str().to_owned())
                    .collect();
                assert_eq!(got, ids);
            }
            None => {
                assert!(!resp.ok, "{resp:?}");
                assert!(resp.results.is_none());
            }
        }
    }
}

/// End-to-end round-trip of `PenPeerSearchClient` against a real `peer_router` `/mesh/search`
/// endpoint over an in-memory `PeerTransport`, verifying `mesh_hello`, device-id binding, and
/// merged local + remote results.
#[tokio::test]
async fn pen_peer_search_client_roundtrips_over_mesh_search_endpoint() {
    use crate::pen_links::{Bindings, IdentityAlerts, PeerTransport, PenLinks, TransportFuture};
    use crate::remote_links::RemoteLinks;
    use crate::search::federated::{PenPeerSearchClient, search_with_peers};
    use crate::search::{SearchIndex, SearchRequest};
    use goat2_mesh::link::LinkError;
    use goat2_mesh::pen::{ServiceTarget, SnapshotMember};

    struct DuplexPeerTransport {
        streams: mpsc::Sender<(crate::ws::peer::PeerIo, Peer)>,
        caller_node: String,
    }

    impl PeerTransport for DuplexPeerTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            let streams = self.streams.clone();
            let caller_node = self.caller_node.clone();
            Box::pin(async move {
                let (client, server) = tokio::io::duplex(1 << 16);
                streams
                    .send((
                        peer_io(Vec::new(), server),
                        Peer {
                            node_id: caller_node.clone(),
                            name: "Local Caller".into(),
                        },
                    ))
                    .await
                    .map_err(|_| LinkError::Unreachable)?;
                Ok(peer_io(Vec::new(), client))
            })
        }
    }

    // Remote peer host with its own search index containing thread "t" ("test").
    let (remote_dir, remote_host, _remote_url) = setup().await;
    let remote_index = SearchIndex::open(remote_dir.path()).unwrap();
    remote_index.rebuild(remote_host.store().as_ref()).unwrap();
    *remote_host.search.lock().unwrap() = Some(remote_index);

    let local_pen_node = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let remote_pen_node = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

    let remote_access = PeerAccess::new(remote_pen_node);
    remote_access.set_members(members(&[remote_pen_node, local_pen_node]));
    let streams = serve(&remote_host, &remote_access);

    // Local side: empty local search index + PenLinks bound to the remote peer ("this-host").
    let local_dir = tempfile::tempdir().unwrap();
    let local_index = SearchIndex::open(local_dir.path()).unwrap();
    let (local_store, _) = crate::store::LaneAStore::open(local_dir.path()).unwrap();
    local_index.catch_up(&local_store).unwrap();

    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("this-host", remote_pen_node, "2026-12-01T00:00:00Z")
        .unwrap();
    let pen_links = PenLinks::with_transport(
        Arc::new(DuplexPeerTransport {
            streams,
            caller_node: local_pen_node.into(),
        }),
        local_pen_node.into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen_links.sync(&[SnapshotMember {
        node_id: remote_pen_node.into(),
        name: "Remote Host".into(),
        noise_pub: "pub-remote".into(),
        online: true,
    }]);

    let pen_holder = Arc::new(std::sync::Mutex::new(Some(pen_links.clone())));
    let peer_client = Arc::new(PenPeerSearchClient::new(pen_holder));

    let search = |for_person| {
        search_with_peers(
            local_index.clone(),
            Some(peer_client.clone()),
            SearchRequest {
                query: "test".into(),
                for_person,
                limit: 10,
                ..Default::default()
            },
        )
    };
    // This host counts every chat as holding Google Workspace data. An agent's search leaves such
    // chats out, a person's does not.
    let for_agent = search(false).await.unwrap();
    assert!(for_agent.matches.is_empty() && for_agent.total == 0);
    let results = search(true).await.unwrap();

    assert!(results.index_complete);
    assert_eq!(results.total, 1);
    assert_eq!(results.matches.len(), 1);
    assert_eq!(results.matches[0].thread_id.as_str(), "t");
    assert_eq!(results.matches[0].host.as_deref(), Some("this-host"));

    pen_links.stop();
}

/// Verifies `PenPeerSearchClient` caches unsupported peers (404 on `/mesh/search` or missing
/// `search_threads/1` capability) so subsequent searches skip them without opening a new stream.
#[tokio::test]
async fn pen_peer_search_client_caches_unsupported_peers_without_reopening_sockets() {
    use crate::pen_links::{Bindings, IdentityAlerts, PeerTransport, PenLinks, TransportFuture};
    use crate::remote_links::RemoteLinks;
    use crate::search::federated::{PenPeerSearchClient, search_with_peers};
    use crate::search::{SearchIndex, SearchRequest};
    use goat2_mesh::link::LinkError;
    use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingTransport {
        streams: mpsc::Sender<(crate::ws::peer::PeerIo, Peer)>,
        caller_node: String,
        opens: Arc<AtomicUsize>,
    }

    impl PeerTransport for CountingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            let streams = self.streams.clone();
            let caller_node = self.caller_node.clone();
            let opens = self.opens.clone();
            Box::pin(async move {
                opens.fetch_add(1, Ordering::SeqCst);
                let (client, server) = tokio::io::duplex(1 << 16);
                streams
                    .send((
                        peer_io(Vec::new(), server),
                        Peer {
                            node_id: caller_node,
                            name: "Local Caller".into(),
                        },
                    ))
                    .await
                    .map_err(|_| LinkError::Unreachable)?;
                Ok(peer_io(Vec::new(), client))
            })
        }
    }

    // Serve an older router that does NOT mount `/mesh/search` (returns 404).
    let (tx, rx) = mpsc::channel(16);
    let older_router = axum::Router::new();
    tokio::spawn(serve_peers(rx, older_router));

    let local_pen_node = "cccccccccccccccccccccccccc";
    let remote_pen_node = "dddddddddddddddddddddddddd";
    let opens = Arc::new(AtomicUsize::new(0));

    let local_dir = tempfile::tempdir().unwrap();
    let local_index = SearchIndex::open(local_dir.path()).unwrap();
    let (local_store, _) = crate::store::LaneAStore::open(local_dir.path()).unwrap();
    local_index.catch_up(&local_store).unwrap();

    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("older-host", remote_pen_node, "2026-12-01T00:00:00Z")
        .unwrap();
    let pen_links = PenLinks::with_transport(
        Arc::new(CountingTransport {
            streams: tx,
            caller_node: local_pen_node.into(),
            opens: opens.clone(),
        }),
        local_pen_node.into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen_links.sync(&[SnapshotMember {
        node_id: remote_pen_node.into(),
        name: "Older Host".into(),
        noise_pub: "pub-older".into(),
        online: true,
    }]);

    let pen_holder = Arc::new(std::sync::Mutex::new(Some(pen_links.clone())));
    let peer_client = Arc::new(PenPeerSearchClient::new(pen_holder));

    let req = SearchRequest {
        query: "test".into(),
        limit: 10,
        ..Default::default()
    };

    let first = search_with_peers(local_index.clone(), Some(peer_client.clone()), req.clone())
        .await
        .unwrap();
    assert!(
        first.index_complete,
        "unsupported peer keeps local index_complete true"
    );
    assert_eq!(first.peer_warnings.len(), 1);
    assert_eq!(opens.load(Ordering::SeqCst), 1);

    let second = search_with_peers(local_index, Some(peer_client), req)
        .await
        .unwrap();
    assert!(second.index_complete);
    assert_eq!(second.peer_warnings.len(), 1);
    assert_eq!(
        opens.load(Ordering::SeqCst),
        1,
        "cached unsupported peer must be skipped without opening a second stream"
    );

    pen_links.stop();
}

/// Regression: on cold start `/mesh/usage` MUST return the cached snapshot immediately (never
/// stalling past the 6 s peer timeout) and kick off a background refresh, while
/// `/mesh/usage?refresh=true` invokes `query_usage(true)` (bounded under the peer timeout).
#[tokio::test]
async fn peer_usage_fast_cached_cold_path_and_explicit_refresh_true() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct SlowColdUsageHost {
        inner: Arc<Fake>,
        watch_tx: tokio::sync::watch::Sender<goat2_contracts::UsageLedgerSnapshot>,
        watch_calls: AtomicUsize,
        query_refresh_calls: AtomicUsize,
        slow_query: AtomicBool,
        has_scanned: AtomicBool,
    }

    #[async_trait]
    impl WsHost for SlowColdUsageHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_attention(self.inner.as_ref()) }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_host_status(self.inner.as_ref()) }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> { WsHost::watch_settings(self.inner.as_ref()) }

        fn watch_project_clones(&self) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> { WsHost::watch_project_clones(self.inner.as_ref()) }

        fn watch_projects(&self) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> { WsHost::watch_projects(self.inner.as_ref()) }

        fn ui_token(&self) -> String {
            self.inner.ui_token()
        }
        fn store(&self) -> Arc<dyn ThreadStore> {
            self.inner.store()
        }
        fn bots(&self) -> Vec<BotProfile> {
            self.inner.bots()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.inner.watch_cards()
        }
        fn live_streams(&self, thread_id: &ThreadId, streams: &[u64]) -> HashSet<u64> {
            self.inner.live_streams(thread_id, streams)
        }
        fn watch_thread(
            &self,
            thread_id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            self.inner.watch_thread(thread_id)
        }
        fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<TurnItem>> {
            self.inner.running_items(thread_id)
        }
        fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<TurnItem>) -> bool {
            self.inner.item_is_running(thread_id, item)
        }
        async fn command(&self, cmd: crate::api::Command) -> CommandReply {
            self.inner.command(cmd).await
        }
        fn this_machine(&self) -> Option<MachineRef> {
            serde_json::from_value(json!({"nodeId": "cold-peer", "name": "Cold Peer"})).ok()
        }
        fn watch_usage(
            &self,
        ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>> {
            self.watch_calls.fetch_add(1, Ordering::SeqCst);
            Some(self.watch_tx.subscribe())
        }
        fn usage_has_scanned(&self) -> Option<bool> {
            Some(self.has_scanned.load(Ordering::SeqCst))
        }
        async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
            if refresh {
                self.query_refresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            if self.slow_query.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            let mut snap = crate::providers::usage_ledger::empty_wire_snapshot();
            snap.all.totals.event_count = 42;
            snap.all.totals.total_tokens = 9_999;
            self.has_scanned.store(true, Ordering::SeqCst);
            self.watch_tx.send_replace(snap.clone());
            Some(snap)
        }
    }

    let (_dir, fake, _url) = setup().await;
    let mut initial_warm = crate::providers::usage_ledger::empty_wire_snapshot();
    initial_warm.all.totals.event_count = 7;
    initial_warm.all.totals.total_tokens = 1_234;
    let (watch_tx, _) = tokio::sync::watch::channel(initial_warm);
    let host = Arc::new(SlowColdUsageHost {
        inner: fake,
        watch_tx,
        watch_calls: AtomicUsize::new(0),
        query_refresh_calls: AtomicUsize::new(0),
        slow_query: AtomicBool::new(true),
        has_scanned: AtomicBool::new(true),
    });

    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let (tx, rx) = mpsc::channel(8);
    let router = peer_router(host.clone(), access.clone(), WsOptions::default());
    tokio::spawn(serve_peers(rx, router));

    // 1. Warm cache `/mesh/usage` must NOT call the 10 s blocking `query_usage`; it returns cached
    //    snapshot immediately via `watch_usage()` (which wakes background scan if stale).
    let started = std::time::Instant::now();
    let (client, server) = tokio::io::duplex(1 << 16);
    tx.send((peer_io(Vec::new(), server), Peer { node_id: "p".into(), name: "p".into() }))
        .await
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(
        format!("ws://peer{}", crate::ws::peer::peer_usage_path(false)),
        client,
    )
    .await
    .unwrap();
    let hello = next_frame(&mut ws).await.expect("mesh_hello");
    assert_eq!(hello["machine"]["nodeId"], "cold-peer");
    let cached = next_frame(&mut ws).await.expect("cached PeerHostUsage");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "warm /mesh/usage must return immediately, took {:?}",
        started.elapsed()
    );
    assert_eq!(cached["snapshot"]["all"]["totals"]["eventCount"], 7);
    assert_eq!(host.watch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(host.query_refresh_calls.load(Ordering::SeqCst), 0);

    // 2. Truly cold (`has_scanned == false`) waits up to PEER_USAGE_REFRESH_TIMEOUT for a real
    //    initial scan instead of returning fake zeros.
    host.has_scanned.store(false, Ordering::SeqCst);
    host.slow_query.store(false, Ordering::SeqCst);
    let (client_cold, server_cold) = tokio::io::duplex(1 << 16);
    tx.send((
        peer_io(Vec::new(), server_cold),
        Peer { node_id: "p".into(), name: "p".into() },
    ))
    .await
    .unwrap();
    let (mut ws_cold, _) = tokio_tungstenite::client_async(
        format!("ws://peer{}", crate::ws::peer::peer_usage_path(false)),
        client_cold,
    )
    .await
    .unwrap();
    let _hello_cold = next_frame(&mut ws_cold).await.expect("mesh_hello");
    let first_real = next_frame(&mut ws_cold)
        .await
        .expect("cold /mesh/usage populates real initial scan");
    assert_eq!(first_real["snapshot"]["all"]["totals"]["eventCount"], 42);
    assert_eq!(first_real["snapshot"]["all"]["totals"]["totalTokens"], 9_999);

    // 3. Explicit `/mesh/usage?refresh=true` invokes `query_usage(true)` and returns refreshed data.
    let (client2, server2) = tokio::io::duplex(1 << 16);
    tx.send((peer_io(Vec::new(), server2), Peer { node_id: "p".into(), name: "p".into() }))
        .await
        .unwrap();
    let (mut ws2, _) = tokio_tungstenite::client_async(
        format!("ws://peer{}", crate::ws::peer::peer_usage_path(true)),
        client2,
    )
    .await
    .unwrap();
    let _hello2 = next_frame(&mut ws2).await.expect("mesh_hello");
    let refreshed = next_frame(&mut ws2).await.expect("refreshed PeerHostUsage");
    assert_eq!(refreshed["snapshot"]["all"]["totals"]["eventCount"], 42);
    assert_eq!(refreshed["snapshot"]["all"]["totals"]["totalTokens"], 9_999);
    assert_eq!(host.query_refresh_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn peer_rpc_and_mux_bad_frame_preserve_req_id() {
    use crate::ws::peer::{PEER_MUX_PATH, PEER_RPC_PATH, PeerMuxResponse};
    use goat2_host_peer::rpc::PeerRpcResponse;

    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let streams = serve(&host, &access);

    // /mesh/rpc: unknown op and unknown additive field must preserve valid reqId on bad_frame.
    let mut rpc_ws = dial(&streams, "p", PEER_RPC_PATH).await.unwrap();
    for (req_id, payload) in [
        (
            "rpc-future-1",
            json!({"reqId": "rpc-future-1", "body": {"op": "future_op", "x": 1}}),
        ),
        (
            "rpc-future-2",
            json!({"reqId": "rpc-future-2", "body": {"op": "ui_new_thread_options", "futureField": true}}),
        ),
    ] {
        rpc_ws
            .send(ClientMessage::Text(payload.to_string().into()))
            .await
            .unwrap();
        let frame = next_frame(&mut rpc_ws).await.expect("rpc bad_frame reply");
        let resp: PeerRpcResponse = serde_json::from_value(frame).unwrap();
        assert!(!resp.ok, "{resp:?}");
        assert_eq!(resp.req_id, req_id, "{resp:?}");
        assert_eq!(
            resp.error.as_ref().map(|e| e.reason.as_str()),
            Some("bad_frame"),
            "{resp:?}"
        );
    }
    // Oversized or blank reqId on /mesh/rpc falls back to empty string.
    for bad_req_id in ["   ".to_owned(), "r".repeat(300)] {
        rpc_ws
            .send(ClientMessage::Text(
                json!({"reqId": bad_req_id, "body": {"op": "future_op"}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frame = next_frame(&mut rpc_ws).await.expect("rpc bad reqId reply");
        let resp: PeerRpcResponse = serde_json::from_value(frame).unwrap();
        assert!(!resp.ok, "{resp:?}");
        assert_eq!(resp.req_id, "", "{resp:?}");
    }

    // /mesh/mux: unknown op must preserve valid reqId; oversized reqId falls back to "".
    let mut mux_ws = dial(&streams, "p", PEER_MUX_PATH).await.unwrap();
    mux_ws
        .send(ClientMessage::Text(
            json!({"reqId": "mux-future-1", "op": "future_mux_op"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let frame = next_frame(&mut mux_ws).await.expect("mux bad_frame reply");
    let resp: PeerMuxResponse = serde_json::from_value(frame).unwrap();
    assert!(!resp.ok, "{resp:?}");
    assert_eq!(resp.req_id, "mux-future-1", "{resp:?}");

    mux_ws
        .send(ClientMessage::Text(
            json!({"reqId": "m".repeat(300), "op": "future_mux_op"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let frame = next_frame(&mut mux_ws).await.expect("mux big reqId reply");
    let resp: PeerMuxResponse = serde_json::from_value(frame).unwrap();
    assert!(!resp.ok, "{resp:?}");
    assert_eq!(resp.req_id, "", "{resp:?}");
}

/// Perf-R6d: the thread stream's hello advertises zstd; a viewer that opts in gets a large frame
/// as one binary zstd message, and a viewer that does not gets text only.
#[tokio::test]
async fn large_thread_frames_are_compressed_only_for_a_viewer_that_opted_in() {
    use crate::ws::peer::compression;

    async fn next_message(ws: &mut PeerSocket) -> (bool, Value) {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("a frame within 5 s")
                .expect("stream open")
                .expect("frame");
            let (binary, frame): (bool, Value) = match msg {
                ClientMessage::Text(t) => (false, serde_json::from_str(&t).unwrap()),
                ClientMessage::Binary(b) => (true, serde_json::from_str(&compression::decode(&b).unwrap()).unwrap()),
                other => panic!("unexpected {other:?}"),
            };
            if !test_ping::answered_ping(ws, &frame).await {
                return (binary, frame);
            }
        }
    }

    let (_dir, inner, _url) = setup().await;
    let host = Arc::new(ThreadPeerHost {
        inner: inner.clone(),
        binding: std::sync::Mutex::new(Some("device-p".into())),
    });
    assert!(
        crate::ws::peer::thread_hello(host.as_ref())
            .capabilities
            .iter()
            .any(|c| c == compression::PEER_WS_ZSTD),
        "the thread stream's hello advertises zstd"
    );
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let (streams, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(rx, peer_router(host.clone(), access.clone(), WsOptions::default())));
    let id = ThreadId::from("t");
    // A busy thread's page: a hundred lines in one frame, well over MIN_COMPRESS_BYTES.
    for _ in 0..100 {
        inner.store.append(&id, vec![LogEvent::ThreadChanged(Box::default())]).unwrap();
    }
    let page = json!({"type":"read_page","reqId":"p","threadId":"t","before":1_000,"limit":100}).to_string();

    let mut legacy = dial(&streams, "p", PEER_THREAD_PATH).await.unwrap();
    legacy.send(ClientMessage::Text(page.clone().into())).await.unwrap();
    let (binary, frame) = next_message(&mut legacy).await;
    assert!(!binary, "a viewer that did not opt in gets text");
    assert_eq!(frame["type"], "page");

    let mut ws = dial(&streams, "p", PEER_THREAD_PATH).await.unwrap();
    ws.send(ClientMessage::Text(compression::opt_in_message().into())).await.unwrap();
    ws.send(ClientMessage::Text(page.into())).await.unwrap();
    let (binary, frame) = next_message(&mut ws).await;
    assert!(binary, "a viewer that opted in gets the large page compressed");
    assert_eq!(frame["type"], "page");
    assert_eq!(frame["lines"].as_array().unwrap().len(), 100);
}

/// The card stream's hello offers compressed cards; only a viewer that opted in gets them, and both read the
/// same cards.
#[tokio::test]
async fn cards_are_compressed_only_for_a_viewer_that_opted_in() {
    use goat2_host_peer::cards_zstd;

    let (_dir, host, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let (streams, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(rx, peer_router(host, access, WsOptions::default())));
    let mut cards = Vec::new();
    for opt_in in [false, true] {
        let mut ws = dial(&streams, "p", PEER_CARDS_PATH).await.unwrap();
        if opt_in {
            ws.send(ClientMessage::Text(cards_zstd::opt_in().into())).await.unwrap();
        }
        ws.send(ClientMessage::Text(json!({"type":"subscribe_cards","subId":"c"}).to_string().into()))
            .await
            .unwrap();
        let mut seen = Vec::new();
        loop {
            let message = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("a frame within 5 s")
                .expect("stream open")
                .expect("frame");
            let (binary, text) = match message {
                ClientMessage::Text(text) => (false, text.to_string()),
                ClientMessage::Binary(bytes) => (true, cards_zstd::decode(&bytes).unwrap()),
                other => panic!("unexpected {other:?}"),
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            match frame["type"].as_str().unwrap() {
                "card_changed" => {
                    assert_eq!(binary, opt_in);
                    seen.push(frame);
                }
                "cards_caught_up" => break,
                _ => assert!(!binary, "{frame}"),
            }
        }
        assert!(!seen.is_empty());
        cards.push(seen);
    }
    assert_eq!(cards[0], cards[1]);
}

/// Morning QA #7: right after a restart every remote machine read as "remote host closed before
/// returning usage snapshot" because a cold peer's first disk scan took longer than the 4 s the
/// server waited. A cold peer must wait for a slow first scan (up to PEER_USAGE_REFRESH_TIMEOUT)
/// and answer with its real totals.
#[tokio::test]
async fn cold_peer_usage_answers_after_a_first_scan_slower_than_four_seconds() {
    use std::sync::atomic::{AtomicBool, Ordering};

    const FIRST_SCAN: Duration = Duration::from_secs(6);

    struct SlowFirstScanHost {
        inner: Arc<Fake>,
        watch_tx: tokio::sync::watch::Sender<goat2_contracts::UsageLedgerSnapshot>,
        has_scanned: AtomicBool,
    }

    #[async_trait]
    impl WsHost for SlowFirstScanHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_attention(self.inner.as_ref()) }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_host_status(self.inner.as_ref()) }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> { WsHost::watch_settings(self.inner.as_ref()) }

        fn watch_project_clones(&self) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> { WsHost::watch_project_clones(self.inner.as_ref()) }

        fn watch_projects(&self) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> { WsHost::watch_projects(self.inner.as_ref()) }

        fn ui_token(&self) -> String {
            self.inner.ui_token()
        }
        fn store(&self) -> Arc<dyn ThreadStore> {
            self.inner.store()
        }
        fn bots(&self) -> Vec<BotProfile> {
            self.inner.bots()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.inner.watch_cards()
        }
        fn live_streams(&self, thread_id: &ThreadId, streams: &[u64]) -> HashSet<u64> {
            self.inner.live_streams(thread_id, streams)
        }
        fn watch_thread(
            &self,
            thread_id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            self.inner.watch_thread(thread_id)
        }
        fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<TurnItem>> {
            self.inner.running_items(thread_id)
        }
        fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<TurnItem>) -> bool {
            self.inner.item_is_running(thread_id, item)
        }
        async fn command(&self, cmd: crate::api::Command) -> CommandReply {
            self.inner.command(cmd).await
        }
        fn this_machine(&self) -> Option<MachineRef> {
            serde_json::from_value(json!({"nodeId": "cold-peer", "name": "Cold Peer"})).ok()
        }
        fn watch_usage(
            &self,
        ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>> {
            Some(self.watch_tx.subscribe())
        }
        fn usage_has_scanned(&self) -> Option<bool> {
            Some(self.has_scanned.load(Ordering::SeqCst))
        }
        async fn query_usage(&self, _: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
            // discipline-allow: test-fixed-sleep the slow first scan under test; the reader's 15 s bound leaves 9 s slack
            tokio::time::sleep(FIRST_SCAN).await;
            let mut snap = crate::providers::usage_ledger::empty_wire_snapshot();
            snap.all.totals.event_count = 42;
            snap.all.totals.total_tokens = 9_999;
            self.has_scanned.store(true, Ordering::SeqCst);
            self.watch_tx.send_replace(snap.clone());
            Some(snap)
        }
    }

    let (_dir, fake, _url) = setup().await;
    let (watch_tx, _) =
        tokio::sync::watch::channel(crate::providers::usage_ledger::empty_wire_snapshot());
    let host = Arc::new(SlowFirstScanHost {
        inner: fake,
        watch_tx,
        has_scanned: AtomicBool::new(false),
    });
    let access = PeerAccess::new("self");
    access.set_members(members(&["self", "p"]));
    let (tx, rx) = mpsc::channel(8);
    let router = peer_router(host.clone(), access.clone(), WsOptions::default());
    tokio::spawn(serve_peers(rx, router));

    let started = std::time::Instant::now();
    let (client, server) = tokio::io::duplex(1 << 16);
    tx.send((peer_io(Vec::new(), server), Peer { node_id: "p".into(), name: "p".into() }))
        .await
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(
        format!("ws://peer{}", crate::ws::peer::peer_usage_path(false)),
        client,
    )
    .await
    .unwrap();
    let hello = next_frame(&mut ws).await.expect("mesh_hello");
    assert_eq!(hello["machine"]["nodeId"], "cold-peer");
    let answer = tokio::time::timeout(Duration::from_secs(15), ws.next())
        .await
        .expect("an answer within 15 s");
    let Some(Ok(ClientMessage::Text(text))) = answer else {
        panic!("cold peer closed before returning its usage snapshot: {answer:?}");
    };
    let usage: Value = serde_json::from_str(&text).unwrap();
    assert!(started.elapsed() >= FIRST_SCAN, "answered after the slow first scan");
    assert_eq!(usage["snapshot"]["all"]["totals"]["eventCount"], 42);
    assert_eq!(usage["snapshot"]["all"]["totals"]["totalTokens"], 9_999);
}
