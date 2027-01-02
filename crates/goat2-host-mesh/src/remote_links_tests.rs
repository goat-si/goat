use super::*;
use goat2_contracts::{ThreadCard, ThreadId};
use goat2_mesh::remote::RemoteEvent;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

const CARD: &str = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");

fn card(id: &str, seq: u64) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
    c.id = ThreadId::from(id);
    c.card_seq = seq;
    c
}

fn machine(node: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node, "name": node})).unwrap()
}

#[test]
fn the_test_remotes_file_takes_only_valid_machines_and_ws_urls() {
    let ok = r#"[{"nodeId":"mesh30-machine-01","name":"Machine 01","url":"ws://127.0.0.1:4100/ws","token":"t"}]"#;
    let remotes = parse_test_remotes(ok).unwrap();
    assert_eq!(
        remotes[0].0,
        machine_named("mesh30-machine-01", "Machine 01")
    );
    for bad in [
        r#"[{"nodeId":"m","name":"M","url":"wss://example.com/ws","token":"t"}]"#,
        r#"[{"nodeId":"m","name":"M","url":"http://127.0.0.1/ws","token":"t"}]"#,
        r#"[{"nodeId":"m","name":"M","url":"ws:///ws","token":"t"}]"#,
        r#"[{"nodeId":"-bad","name":"M","url":"ws://127.0.0.1/ws","token":"t"}]"#,
        r#"[{"nodeId":"m","name":"M","url":"ws://127.0.0.1/ws","token":"t","extra":1}]"#,
        r#"{"nodeId":"m"}"#,
    ] {
        assert!(parse_test_remotes(bad).is_err(), "{bad}");
    }
    let many: Vec<_> = (0..257)
        .map(|i| serde_json::json!({"nodeId": format!("m{i}"), "name": "M", "url": "ws://127.0.0.1/ws", "token": "t"}))
        .collect();
    assert!(parse_test_remotes(&serde_json::to_string(&many).unwrap()).is_err());
}

fn machine_named(node: &str, name: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node, "name": name})).unwrap()
}

#[test]
fn persistent_mirror_reopens_cards_cursor_and_empty_machine_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cards.sqlite");
    let links = RemoteLinks::with_cache(&path).unwrap();
    let hub = links.hub();
    let mut feed = hub.attach(machine_named("m", "Named machine")).unwrap();
    feed.apply(|p| {
        p.begin_replay();
        (p.changed(card("x", 7)), ())
    });
    feed.apply(|p| (p.caught_up(Epoch::new("epoch"), 8), ()));
    feed.apply(|p| (p.changed(card("x", 9)), ()));
    assert!(hub.detach("m"));
    let mut empty = hub.attach(machine_named("empty", "Empty machine")).unwrap();
    empty.apply(|p| {
        p.begin_replay();
        (p.caught_up(Epoch::new("epoch"), 0), ())
    });
    assert!(hub.detach("empty"));
    links.stop_all();
    drop(feed);
    drop(empty);
    drop(hub);
    drop(links);
    let reopened = RemoteLinks::with_cache(&path).unwrap();
    let hub = reopened.hub();
    let answer = hub.answer(None);
    assert_eq!(answer.machines.len(), 2);
    assert_eq!(answer.machines[0].machine.name, "Empty machine");
    assert_eq!(answer.machines[1].machine.name, "Named machine");
    assert!(!answer.machines[1].reachable);
    assert_eq!(answer.machines[1].changes.len(), 1);
    let mut feed = hub.attach(machine("m")).unwrap();
    assert_eq!(
        feed.apply(|p| (vec![], p.resume_from())),
        Some((Epoch::new("epoch"), 9))
    );
}

#[test]
fn cache_open_failure_keeps_an_usable_memory_hub() {
    let dir = tempfile::tempdir().unwrap();
    let links =
        RemoteLinks::with_cache_or_default(&dir.path().join("missing").join("cache.sqlite"));
    assert!(links.hub().attach(machine("m")).is_ok());
}

/// What the fake remote saw on one connection: the bearer token and the subscribe frame.
type Seen = (Option<String>, serde_json::Value);

/// A remote goat2-host stand-in speaking the wire: per connection it reports what it saw, sends one card and a
/// caught_up at seq 7 (epoch "r1"), pings, and expects a pong before it closes the connection.
// the handshake callback's error type is tungstenite's own
#[allow(clippy::result_large_err)]
async fn fake_remote() -> (String, tokio::sync::mpsc::UnboundedReceiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let (seen_tx, seen) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let seen_tx = seen_tx.clone();
            tokio::spawn(async move {
                let mut auth = None;
                let mut ws = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |req: &Request, res: Response| -> Result<Response, ErrorResponse> {
                        auth = req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        Ok(res)
                    },
                )
                .await
                .unwrap();
                let Some(Ok(Message::Text(sub))) = ws.next().await else {
                    return;
                };
                let sub: serde_json::Value = serde_json::from_str(&sub).unwrap();
                let sub_id = sub["subId"].as_str().unwrap().to_owned();
                let _ = seen_tx.send((auth, sub));
                let frames = [
                    serde_json::to_string(&HostFrame::CardChanged {
                        sub_id: sub_id.clone(),
                        card: Box::new(card("x", 7)),
                    })
                    .unwrap(),
                    serde_json::to_string(&HostFrame::CardsCaughtUp {
                        sub_id: sub_id.clone(),
                        cursor: CardCursor::local(Epoch::new("r1"), 7),
                        remotes_truncated: Vec::new(),
                        delta: false,
                        event_log_id: None,
                    })
                    .unwrap(),
                    serde_json::to_string(&HostFrame::Ping {
                        at: "2026-11-30T00:00:00Z".into(),
                    })
                    .unwrap(),
                ];
                for f in frames {
                    ws.send(Message::Text(f.into())).await.unwrap();
                }
                // the pong, then drop the connection: the link must come back resuming from 7
                while let Some(Ok(msg)) = ws.next().await {
                    if let Message::Text(t) = msg
                        && t.contains("\"pong\"")
                    {
                        break;
                    }
                }
            });
        }
    });
    (url, seen)
}

/// A link over the real WebSocket transport: bearer token, the remote's own cards (no includeRemote), the card in
/// the hub tagged with its machine, pings answered, and a dropped connection resumed from the caught_up cursor.
#[tokio::test]
async fn a_ws_link_subscribes_answers_pings_and_resumes_from_its_cursor() {
    let (url, mut seen) = fake_remote().await;
    let links = RemoteLinks::new();
    let mut rx = links.hub().subscribe();
    links
        .add(
            machine("m"),
            WsCardSource::new(&url, "secret").unwrap(),
            DialRank::Direct,
        )
        .unwrap();
    let (auth, sub) = tokio::time::timeout(Duration::from_secs(10), seen.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(auth.as_deref(), Some("Bearer secret"));
    assert_eq!(sub["type"], "subscribe_cards");
    assert!(
        sub.get("includeRemote").is_none() && sub["after"].is_null(),
        "{sub}"
    );
    loop {
        if let RemoteEvent::Changes {
            synced: true,
            changes,
            ..
        } = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            assert_eq!(changes.len(), 1);
            break;
        }
    }
    // the remote closes after the pong; the link resumes from the remote's caught_up cursor
    let (_, sub) = tokio::time::timeout(Duration::from_secs(10), seen.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        sub["after"],
        serde_json::json!({"epoch": "r1", "cardSeq": 7})
    );
    let stats = links.stats();
    assert_eq!(stats[0].1.dials, 2);
    assert_eq!(
        links.hub().counters()[0].held,
        1,
        "the resume re-sent nothing new"
    );
    assert!(links.remove("m"));
    assert!(!links.remove("m"));
}

/// The debug routes: behind the UI token, /debug/mesh lists each link with its dials and the gate's peak, and
/// /debug/mesh/remove drops one remote at run time (404 for an unknown one).
#[tokio::test]
async fn the_mesh_debug_routes_report_links_and_remove_one() {
    let (url, mut seen) = fake_remote().await;
    let links = RemoteLinks::new();
    links
        .add(
            machine("m"),
            WsCardSource::new(&url, "secret").unwrap(),
            DialRank::Direct,
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), seen.recv())
        .await
        .unwrap()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = debug_router(links.clone(), "ui".into(), Default::default());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let http = reqwest::Client::new();
    let denied = http.get(format!("{base}/debug/mesh")).send().await.unwrap();
    assert_eq!(denied.status(), 401);
    let mesh: serde_json::Value = http
        .get(format!("{base}/debug/mesh"))
        .bearer_auth("ui")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mesh["machines"][0]["nodeId"], "m");
    assert!(mesh["machines"][0]["dials"].as_u64().unwrap() >= 1);
    assert!(
        mesh["machines"][0]["history"][0]["startedMs"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(mesh["maxDialsInFlight"].as_u64().unwrap() <= 4);
    // the gate's order: granted, then connected, then the slot back
    let d = &mesh["machines"][0]["history"][0];
    let order = |k: &str| d[k].as_u64().unwrap_or_else(|| panic!("{k}: {d}"));
    assert!(
        order("startedSeq") < order("endedSeq") && order("endedSeq") < order("releasedSeq"),
        "{d}"
    );
    let remove = |node: &'static str| {
        http.post(format!("{base}/debug/mesh/remove"))
            .bearer_auth("ui")
            .body(serde_json::json!({ "nodeId": node }).to_string())
            .send()
    };
    assert_eq!(remove("m").await.unwrap().status(), 200);
    assert_eq!(remove("m").await.unwrap().status(), 404);
}

/// A WebSocket pair over memory: the test plays the peer on `server`.
async fn ws_pair() -> (
    tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
    tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (client, server) = tokio::join!(
        tokio_tungstenite::client_async("ws://goat2/mesh/cards", a),
        tokio_tungstenite::accept_async(b)
    );
    (client.unwrap().0, server.unwrap())
}

fn hello_frame(min: u32, max: u32, device: &str) -> String {
    serde_json::json!({"type":"mesh_hello","hello":{"protocolVersion":max,"minProtocolVersion":min,"capabilities":["cards","from-the-future"],"hostVersion":"9"},"machine":{"nodeId":device,"name":"Peer"}}).to_string()
}

/// The peer stream's first frame decides: a mesh_hello in range naming the expected machine passes; anything else
/// refuses the link (contract HostFrame::MeshHello).
#[tokio::test(start_paused = true)]
async fn a_peer_link_starts_only_after_a_valid_mesh_hello() {
    let expect = HelloCheck {
        expect_device: Some("device-a".into()),
    };
    let (mut client, mut server) = ws_pair().await;
    server
        .send(Message::Text(hello_frame(1, 3, "device-a").into()))
        .await
        .unwrap();
    let hello = read_hello(&mut client, &expect).await.unwrap();
    assert_eq!(hello.machine.node_id, "device-a");
    assert!(
        hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == "from-the-future"),
        "unknown flags are kept"
    );

    for (first, want) in [
        (hello_frame(2, 3, "device-a"), HelloError::Version),
        (hello_frame(1, 1, "device-b"), HelloError::Identity),
        (
            serde_json::json!({"type":"ping","at":"2026-11-30T00:00:00Z"}).to_string(),
            HelloError::NotFirst,
        ),
    ] {
        let (mut client, mut server) = ws_pair().await;
        server.send(Message::Text(first.into())).await.unwrap();
        assert_eq!(read_hello(&mut client, &expect).await.unwrap_err(), want);
    }
    // nothing within MESH_HELLO_WAIT_SECS
    let (mut client, _server) = ws_pair().await;
    assert_eq!(
        read_hello(&mut client, &expect).await.unwrap_err(),
        HelloError::Missing
    );
}

/// Of a peer that offers them this host asks for compressed cards before it subscribes and reads both forms;
/// a frame that does not decode ends the link. Any other peer is asked for nothing.
#[tokio::test]
async fn compressed_cards_are_asked_for_when_offered_and_read() {
    let mut hello = goat2_host_peer::hello::this_hello();
    let text_only = Arc::default();
    assert!(!CardsAsk::of(&hello, &text_only).compressed);
    hello
        .capabilities
        .push(cards_zstd::PEER_CARDS_ZSTD.to_owned());
    let ask = CardsAsk::of(&hello, &text_only);
    assert!(ask.compressed);

    let (client, mut server) = ws_pair().await;
    let mut conn = start_cards_with(client, None, ask).await.unwrap();
    let first = server.next().await.unwrap().unwrap();
    assert!(cards_zstd::is_opt_in(first.to_text().unwrap()));
    let sub = server.next().await.unwrap().unwrap();
    assert!(sub.to_text().unwrap().contains("subscribe_cards"));
    let card = |seq| {
        serde_json::to_string(&HostFrame::CardChanged {
            sub_id: "mesh-cards".into(),
            card: Box::new(card("x", seq)),
        })
        .unwrap()
    };
    let packed = cards_zstd::encode(&card(3)).expect("a card shrinks");
    for message in [
        Message::Binary(packed.into()),
        Message::Text(card(4).into()),
        Message::Binary(b"junk".as_slice().into()),
    ] {
        server.send(message).await.unwrap();
    }
    for seq in [3, 4] {
        match conn.next().await {
            Some(SourceFrame::Changed(card)) => assert_eq!(card.card_seq, seq),
            _ => panic!("card {seq} did not arrive"),
        }
    }
    assert!(conn.next().await.is_none());
    // The same card would not decode again either: the next connection asks for text.
    assert!(!CardsAsk::of(&hello, &text_only).compressed);
}

/// Bytes that decompress to something that is no JSON are the same failure.
#[tokio::test]
async fn a_compressed_card_that_is_no_json_makes_the_link_ask_for_text() {
    let (client, mut server) = ws_pair().await;
    let ask = CardsAsk {
        compressed: true,
        ..CardsAsk::default()
    };
    let text_only = Arc::clone(&ask.text_only);
    let mut conn = start_cards_with(client, None, ask).await.unwrap();
    let whole = serde_json::to_string(&HostFrame::CardChanged {
        sub_id: "mesh-cards".into(),
        card: Box::new(card("x", 3)),
    })
    .unwrap();
    let packed = cards_zstd::encode(&whole[..whole.len() - 1]).expect("compressed");
    server.send(Message::Binary(packed.into())).await.unwrap();
    let next = tokio::time::timeout(std::time::Duration::from_secs(5), conn.next()).await;
    assert!(matches!(next, Ok(None)));
    assert!(text_only.load(std::sync::atomic::Ordering::SeqCst));
}

/// After the hello: a frame type this build cannot read is skipped (logged once) and the link goes on; a second
/// mesh_hello ends it.
#[tokio::test]
async fn unknown_peer_frames_are_skipped_and_a_second_hello_ends_the_link() {
    let (client, mut server) = ws_pair().await;
    let mut conn = start_cards(client, None).await.unwrap();
    let sub = server.next().await.unwrap().unwrap();
    assert!(sub.to_text().unwrap().contains("subscribe_cards"));
    let card = serde_json::to_string(&HostFrame::CardChanged {
        sub_id: "mesh-cards".into(),
        card: Box::new(card("x", 3)),
    })
    .unwrap();
    for f in [
        serde_json::json!({"type":"a_frame_from_a_newer_peer","subId":"mesh-cards"}).to_string(),
        serde_json::json!({"type":"a_frame_from_a_newer_peer","n":2}).to_string(),
        card,
    ] {
        server.send(Message::Text(f.into())).await.unwrap();
    }
    assert!(matches!(conn.next().await, Some(SourceFrame::Changed(c)) if c.card_seq == 3));
    server
        .send(Message::Text(hello_frame(1, 1, "device-a").into()))
        .await
        .unwrap();
    assert_eq!(conn.next().await, None);
}

/// Lane E P2 on 57cd487b04: one deadline for the hello wait, so a peer that only pings is refused.
#[tokio::test(start_paused = true)]
async fn a_peer_that_only_pings_never_sends_a_hello_and_is_refused() {
    let (mut client, mut server) = ws_pair().await;
    let pinger = tokio::spawn(async move {
        loop {
            if server.send(Message::Ping(Vec::new().into())).await.is_err() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    assert_eq!(
        read_hello(&mut client, &HelloCheck::default())
            .await
            .unwrap_err(),
        HelloError::Missing
    );
    pinger.abort();
}

/// Lane E P2 on 57cd487b04: a frame of a type the link reads that fails to decode ends the link (the reconnect
/// catches up); an unknown type is skipped.
#[tokio::test]
async fn a_malformed_card_frame_ends_the_link() {
    let (client, mut server) = ws_pair().await;
    let mut conn = start_cards(client, None).await.unwrap();
    let _sub = server.next().await;
    server
        .send(Message::Text(
            serde_json::json!({"type":"card_changed","subId":"mesh-cards","card":{"id":7}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(conn.next().await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_add_and_remove_stay_atomic_with_hub() {
    struct IdleConn;
    impl CardConn for IdleConn {
        async fn next(&mut self) -> Option<SourceFrame> {
            std::future::pending().await
        }
    }
    struct IdleSource;
    impl CardSource for IdleSource {
        type Conn = IdleConn;
        async fn open(&mut self, _after: Option<(Epoch, u64)>) -> Result<Self::Conn, LinkError> {
            Ok(IdleConn)
        }
    }

    let links = RemoteLinks::new();
    let handle = tokio::runtime::Handle::current();

    for round in 0..50 {
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let ok_adds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for idx in 0..4 {
                let links = links.clone();
                let barrier = barrier.clone();
                let handle = handle.clone();
                let ok_adds = ok_adds.clone();
                scope.spawn(move || {
                    let _enter = handle.enter();
                    barrier.wait();
                    if idx < 2 {
                        if links
                            .add(machine("m"), IdleSource, DialRank::Direct)
                            .is_ok()
                        {
                            ok_adds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }
                    } else {
                        let _ = links.remove("m");
                    }
                });
            }
        });
        // After every round, RemoteLinks and RemoteCards must agree on whether "m" is attached.
        let has_link = links.has_link("m");
        let hub_has = links.hub().counters().iter().any(|c| c.node_id == "m");
        assert_eq!(
            has_link, hub_has,
            "round {round}: RemoteLinks and RemoteCards diverged (has_link={has_link}, hub_has={hub_has})"
        );
        links.remove("m");
        assert!(!links.has_link("m"));
        assert!(
            links.hub().counters().is_empty(),
            "round {round}: hub must be empty after remove"
        );
    }
}

/// Review r1 P1 1 and P2: a policy detach takes ownership from the link before its task is aborted, so the aborted
/// task's feed (dropped on whichever worker) never purges the machine; 200 rounds keep it held with no Left.
/// stop_all then purges every machine, the detached one included.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_link_keeps_its_machine_and_stop_all_purges_detached_machines_too() {
    struct IdleConn;
    impl CardConn for IdleConn {
        async fn next(&mut self) -> Option<SourceFrame> {
            std::future::pending().await
        }
    }
    struct IdleSource;
    impl CardSource for IdleSource {
        type Conn = IdleConn;
        async fn open(&mut self, _after: Option<(Epoch, u64)>) -> Result<Self::Conn, LinkError> {
            Ok(IdleConn)
        }
    }
    let links = RemoteLinks::new();
    let mut rx = links.hub().subscribe();
    for round in 0..200 {
        links
            .add(machine("m"), IdleSource, DialRank::Direct)
            .unwrap_or_else(|e| panic!("round {round}: {e}"));
        tokio::task::yield_now().await;
        assert!(links.detach("m"), "round {round}");
        assert!(!links.has_link("m"));
    }
    // let the aborted tasks finish dropping their feeds on the other workers
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    let counters = links.hub().counters();
    assert_eq!(counters.len(), 1);
    assert!(!counters[0].attached);
    while let Ok(event) = rx.try_recv() {
        assert!(
            !matches!(event, RemoteEvent::Left { .. }),
            "a policy detach is never a Left"
        );
    }
    links.stop_all();
    assert!(links.hub().counters().is_empty());
    assert!(
        matches!(rx.try_recv(), Ok(RemoteEvent::Left { machine, .. }) if machine.node_id == "m")
    );
}

/// PERF-P1-08: a card stream whose peer sends nothing for PEER_SILENCE_TIMEOUT ends (the link reconnects), counted
/// from the last message across reads a batch window cancelled; a peer that pings every interval keeps it open.
#[tokio::test(start_paused = true)]
async fn a_silent_card_stream_ends_after_the_silence_timeout_and_a_pinged_one_stays() {
    let (client, mut server) = ws_pair().await;
    let mut conn = start_cards(client, None).await.unwrap();
    let _sub = server.next().await;
    let started = tokio::time::Instant::now();
    // A read cancelled after 60 s (a batch window) does not restart the wait.
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(60), conn.next())
            .await
            .is_err()
    );
    assert_eq!(conn.next().await, None);
    assert_eq!(started.elapsed(), PEER_SILENCE_TIMEOUT);

    let (client, mut server) = ws_pair().await;
    let mut conn = start_cards(client, None).await.unwrap();
    let _sub = server.next().await;
    let pinger = tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(
            goat2_contracts::limits::PING_INTERVAL_SECS,
        ));
        loop {
            every.tick().await;
            let ping = serde_json::json!({"type":"ping","at":"2026-11-30T00:00:00Z"}).to_string();
            if server.send(Message::Text(ping.into())).await.is_err() {
                return;
            }
            // The link answers each ping; read the pongs so the memory pipe never fills.
            let _ = server.next().await;
        }
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(600), conn.next())
            .await
            .is_err(),
        "a pinged card stream ended"
    );
    pinger.abort();
}
