// The peer router (R-D S13; owner and lane E conditions, 2026-11-30).
use super::*;
use crate::ws::peer::{Peer, PeerAccess, PeerCapability, PEER_CARDS_PATH, peer_io, peer_router, serve_peers};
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
    let status2 = next_frame(&mut ws2).await.expect("PeerHostStatus frame after unrelated churn");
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

