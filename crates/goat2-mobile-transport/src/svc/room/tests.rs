use super::*;
use std::sync::atomic::AtomicUsize;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn phone() -> PenIdentity {
    PenIdentity::from_phone_noise_key([0x7a; 32]).expect("phone identity")
}

// Go oracle (the Go phone client before mobile Pen L3-B, vector 05 phone identity): see the L2-A devlog for the generator.
const ACCT: &str = "acct_vec-1.a:b";
const GO_ENC_KEY: &str = "146baf903553f175a20bf4944f0cb437a397899eb09af7c01dc524e0dae587ed";
const GO_TAG: &str = "e21ac24c40b480546109c3dee1ff7afd7be3f735685ee0087c5b981be576895f";
const GO_PLAIN: &str =
    r#"{"type":"delta","nodes":[{"nodeId":"abc","online":true,"lastSeenMs":5}]}"#;
const GO_ENVELOPE: &str = "0194cd9b2ffe41d759c367cce89cc38f9883cdea896463d3d70e2548696eb9ad6d93eced7f458482805fc5742654d6a897549117e45edc49ce78911c5980f92f8a43438699b9336bed3bcc4e1a094b9ee230ed3c55ed7da05da11986f67f811a9bf02a38d3";
const GO_CHALLENGE_MSG: &str = "70656e2d6163636f756e742d726f6f6d2d76317773733a2f2f72656c61792e6578616d706c6500616363745f7665632d312e613a6200a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf";
const GO_AUTH_ANSWER: &str = "15e383807d4ca7e38fc3024ae663053eaf498e075bbb650dad22a608df2a3582d485c78ecc778240b00f9840dd53137a04b8133f0e358e1b176b438ed5220f5c3038f5d46820dce6afa57ce77504f8ffa26b48af08031774c3dee4486b081309e21ac24c40b480546109c3dee1ff7afd7be3f735685ee0087c5b981be576895f";

fn room_key() -> Vec<u8> {
    (0u8..32).collect()
}

#[test]
fn room_crypto_is_byte_equal_to_go() {
    let key = room_key();
    assert_eq!(hex(&*room_enc_key(ACCT, &key)), GO_ENC_KEY);
    assert_eq!(hex(&*room_tag(ACCT, &key)), GO_TAG);
    let challenge: Vec<u8> = (0xa0u8..=0xbf).collect();
    assert_eq!(
        hex(&challenge_message("wss://relay.example", ACCT, &challenge)),
        GO_CHALLENGE_MSG
    );
    let tag = room_tag(ACCT, &key);
    assert_eq!(
        hex(&auth_answer(
            &phone(),
            "wss://relay.example",
            ACCT,
            &challenge,
            &tag
        )),
        GO_AUTH_ANSWER
    );
    let go = unhex(GO_ENVELOPE);
    let cipher = RoomCipher::new(ACCT, &key).unwrap();
    assert_eq!(
        cipher.open(&go).unwrap().as_slice(),
        GO_PLAIN.as_bytes(),
        "Rust opens Go's envelope"
    );
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&go[1..13]);
    assert_eq!(
        hex(&cipher.seal_with_nonce(&nonce, GO_PLAIN.as_bytes()).unwrap()),
        GO_ENVELOPE,
        "Rust seals Go's bytes with Go's nonce"
    );
}

#[test]
fn envelopes_refuse_tampering_and_bad_inputs() {
    let key = room_key();
    let env = encrypt_account_room_payload(ACCT, &key, b"hello").unwrap();
    assert_eq!(env[0], 1);
    assert_eq!(env.len(), 1 + 12 + 5 + 16);
    assert_eq!(
        decrypt_account_room_payload(ACCT, &key, &env)
            .unwrap()
            .as_slice(),
        b"hello"
    );
    let mut flipped = env.clone();
    *flipped.last_mut().unwrap() ^= 1;
    assert!(matches!(
        decrypt_account_room_payload(ACCT, &key, &flipped),
        Err(RoomError::DecryptFailed)
    ));
    assert!(
        matches!(
            decrypt_account_room_payload("other", &key, &env),
            Err(RoomError::DecryptFailed)
        ),
        "AAD binds the account"
    );
    let mut v2 = env.clone();
    v2[0] = 2;
    assert!(matches!(
        decrypt_account_room_payload(ACCT, &key, &v2),
        Err(RoomError::MalformedEnvelope)
    ));
    assert!(matches!(
        decrypt_account_room_payload(ACCT, &key, &env[..28]),
        Err(RoomError::MalformedEnvelope)
    ));
    assert!(matches!(
        encrypt_account_room_payload("..", &key, b"x"),
        Err(RoomError::InvalidAccountId)
    ));
    assert!(matches!(
        encrypt_account_room_payload(ACCT, &key[..31], b"x"),
        Err(RoomError::InvalidRoomKey)
    ));
    assert!(encrypt_account_room_payload(ACCT, &key, &vec![0; ACCOUNT_ROOM_MAX_PLAINTEXT]).is_ok());
    assert!(matches!(
        encrypt_account_room_payload(ACCT, &key, &vec![0; ACCOUNT_ROOM_MAX_PLAINTEXT + 1]),
        Err(RoomError::PayloadTooLarge)
    ));
    let max =
        encrypt_account_room_payload(ACCT, &key, &vec![0; ACCOUNT_ROOM_MAX_PLAINTEXT]).unwrap();
    assert!(
        max.len() <= ACCOUNT_ROOM_MAX_MESSAGE,
        "the largest envelope fits the relay's message ceiling"
    );
}

fn node(id: &str, seen: i64) -> NodePresence {
    NodePresence {
        node_id: id.into(),
        name: format!("n-{id}"),
        online: true,
        last_seen_ms: seen,
        ..Default::default()
    }
}

fn msg(kind: &str, nodes: &[NodePresence]) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({ "type": kind, "nodes": nodes })).unwrap()
}

#[test]
fn presence_follows_go_snapshot_delta_and_eviction() {
    // Ported from the Go phone client's TestAccountRoomSnapshotEvictsRemovedNodesAndCapsPresence (deleted in L3-B).
    let mut book = PresenceBook::default();
    book.apply(&msg(
        "delta",
        &[node("node-keep", 2000), node("node-stale", 1500)],
    ))
    .unwrap();
    let mut keep_old = node("node-keep", 1000);
    keep_old.online = false;
    book.apply(&msg("snapshot", &[keep_old, node("node-added", 1800)]))
        .unwrap();
    let snap: serde_json::Value = serde_json::from_str(&book.snapshot_json(ACCT)).unwrap();
    let ids: Vec<&str> = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec!["node-added", "node-keep"],
        "a snapshot drops nodes it no longer names, sorted by id"
    );
    assert_eq!(
        snap["nodes"][1]["lastSeenMs"], 2000,
        "the fresher local entry wins"
    );
    assert_eq!(snap["accountId"], ACCT);
    book.apply(&msg("", &[node("node-keep", 10)])).unwrap();
    assert_eq!(book.len(), 2, "an older delta changes nothing");
    let many: Vec<NodePresence> = (0..600).map(|i| node(&format!("n{i:04}"), i)).collect();
    book.apply(&msg("snapshot", &many)).unwrap();
    assert_eq!(book.len(), ACCOUNT_ROOM_MAX_PRESENCE);
    let snap: serde_json::Value = serde_json::from_str(&book.snapshot_json(ACCT)).unwrap();
    assert_eq!(
        snap["nodes"][0]["nodeId"], "n0088",
        "the 88 oldest were evicted"
    );
    book.apply(&msg("delta", &[node("old-newcomer", 1)]))
        .unwrap();
    assert!(
        !book.snapshot_json(ACCT).contains("old-newcomer"),
        "a newcomer older than the oldest is dropped"
    );
    book.apply(&msg("delta", &[node("new-newcomer", 10_000)]))
        .unwrap();
    let s = book.snapshot_json(ACCT);
    assert!(
        s.contains("new-newcomer") && !s.contains("\"n0088\""),
        "a newer newcomer evicts the oldest"
    );
    assert!(matches!(
        book.apply(&msg("weird", &[])),
        Err(RoomError::UnknownPresenceType)
    ));
    assert!(matches!(
        book.apply(b"not json"),
        Err(RoomError::MalformedPresence)
    ));
    book.apply(br#"{"type":"delta","nodes":null}"#).unwrap();
}

#[test]
fn a_websocket_upgrade_answer_must_be_complete() {
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let good = || {
        let mut h = hyper::HeaderMap::new();
        h.insert(hyper::header::UPGRADE, "websocket".parse().unwrap());
        h.insert(
            hyper::header::CONNECTION,
            "keep-alive, Upgrade".parse().unwrap(),
        );
        h.insert(
            hyper::header::SEC_WEBSOCKET_ACCEPT,
            derive_accept_key(key.as_bytes()).parse().unwrap(),
        );
        h
    };
    check_upgrade_answer(101, &good(), key).expect("a complete answer");
    assert!(matches!(
        check_upgrade_answer(200, &good(), key),
        Err(RoomError::Upgrade("status"))
    ));
    assert!(matches!(
        check_upgrade_answer(302, &good(), key),
        Err(RoomError::Upgrade("status"))
    ));
    let mut h = good();
    h.remove(hyper::header::UPGRADE);
    assert!(check_upgrade_answer(101, &h, key).is_err());
    let mut h = good();
    h.insert(hyper::header::CONNECTION, "close".parse().unwrap());
    assert!(check_upgrade_answer(101, &h, key).is_err());
    let mut h = good();
    h.insert(
        hyper::header::SEC_WEBSOCKET_ACCEPT,
        "wrong".parse().unwrap(),
    );
    assert!(check_upgrade_answer(101, &h, key).is_err());
    let mut h = good();
    h.insert(
        hyper::header::SEC_WEBSOCKET_EXTENSIONS,
        "permessage-deflate".parse().unwrap(),
    );
    assert!(check_upgrade_answer(101, &h, key).is_err());
    let mut h = good();
    h.insert(
        hyper::header::SEC_WEBSOCKET_PROTOCOL,
        "chat".parse().unwrap(),
    );
    assert!(check_upgrade_answer(101, &h, key).is_err());
}

#[test]
fn room_key_answers_take_the_hosts_shapes() {
    let full = br#"{"accountId":"acct","meshId":"mesh","epoch":3,"roomKey":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","relayUrl":"wss://r"}"#;
    let r = parse_room_key_answer(200, full).unwrap();
    assert_eq!(
        (
            r.account_id.as_str(),
            r.mesh_id.as_str(),
            r.relay_url.as_str(),
            r.epoch
        ),
        ("acct", "mesh", "wss://r", Some(3))
    );
    assert_eq!(
        *r.room_key_bytes().unwrap(),
        *<&[u8; 32]>::try_from(room_key().as_slice()).unwrap()
    );
    let r = parse_room_key_answer(
        200,
        br#"{"accountId":"a","meshId":"m","roomKey":"k","relayUrl":null}"#,
    )
    .unwrap();
    assert_eq!(r.relay_url, "");
    assert!(matches!(r.room_key_bytes(), Err(RoomError::InvalidRoomKey)));
    let r = parse_room_key_answer(403, b"{\"error\":\"phone_revoked\"}").unwrap();
    assert_eq!(r.status, 403);
    assert!(r.room_key.is_empty() && r.account_id.is_empty());
    assert!(matches!(
        parse_room_key_answer(200, b"nope"),
        Err(RoomError::MalformedRoomKey)
    ));
    let printed = format!("{:?}", parse_room_key_answer(200, full).unwrap());
    assert!(!printed.contains("AAECAw"), "{printed}");
    let bridge = parse_room_key_answer(200, full).unwrap().to_bridge_json();
    assert!(bridge.contains("\"roomKey\":\"AAECAw") && bridge.contains("\"status\":200"));
}

#[tokio::test]
async fn the_room_key_get_is_one_bounded_request_with_connection_close() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (near, mut far) = tokio::io::duplex(1 << 16);
    let peer = tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        let n = far.read(&mut buf).await.unwrap();
        let head = String::from_utf8_lossy(&buf[..n]).to_string();
        let body = r#"{"accountId":"a","meshId":"m","roomKey":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","relayUrl":"wss://r"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        far.write_all(resp.as_bytes()).await.unwrap();
        head
    });
    let r = room_key_exchange(CappedIo::new(near, ROOM_KEY_MAX_RESPONSE_BYTES), "nodeid")
        .await
        .unwrap();
    assert_eq!(r.status, 200);
    let head = peer.await.unwrap();
    assert!(
        head.starts_with("GET /api/account/room-key HTTP/1.1\r\n"),
        "{head}"
    );
    let lower = head.to_ascii_lowercase();
    assert!(
        lower.contains("host: nodeid\r\n")
            && lower.contains("accept: application/json\r\n")
            && lower.contains("connection: close\r\n"),
        "{head}"
    );
}

#[tokio::test]
async fn a_room_key_answer_over_8_kib_in_all_is_refused() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (pad_header, body_len) in [(0usize, 8150usize), (7000, 1500), (0, 9000)] {
        let (near, mut far) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            let _ = far.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nX-Pad: {}\r\nContent-Length: {body_len}\r\n\r\n{}",
                "p".repeat(pad_header),
                "a".repeat(body_len)
            );
            let _ = far.write_all(resp.as_bytes()).await;
            std::future::pending::<()>().await;
        });
        let r = room_key_exchange(CappedIo::new(near, ROOM_KEY_MAX_RESPONSE_BYTES), "n").await;
        assert!(
            matches!(r, Err(RoomError::TooLarge) | Err(RoomError::Http(_))),
            "head {pad_header} body {body_len}: {r:?}"
        );
    }
}

// ---- The subscription against an in-process room peer ----

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    State(String),
    Error(String),
    Presence(String),
}

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Ev>>,
    changed: Notify,
    stop_on_presence: Mutex<Option<Arc<AccountRoomSub>>>,
}

impl Recorder {
    fn push(&self, e: Ev) {
        self.events.lock().unwrap().push(e);
        self.changed.notify_waiters();
    }
    fn all(&self) -> Vec<Ev> {
        self.events.lock().unwrap().clone()
    }
    /// Wait (bounded readiness) until `f` holds over the events.
    async fn until(&self, what: &str, f: impl Fn(&[Ev]) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if f(&self.events.lock().unwrap()) {
                return;
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                panic!("timed out waiting for {what}: {:?}", self.all());
            }
        }
    }
}

impl AccountRoomListener for Recorder {
    fn on_presence(&self, s: String) {
        self.push(Ev::Presence(s));
        if let Some(sub) = self.stop_on_presence.lock().unwrap().take() {
            sub.stop();
        }
    }
    fn on_state(&self, s: String) {
        self.push(Ev::State(s));
    }
    fn on_error(&self, m: String) {
        self.push(Ev::Error(m));
    }
}

fn count(evs: &[Ev], e: &Ev) -> usize {
    evs.iter().filter(|x| *x == e).count()
}

fn has_error(evs: &[Ev], needle: &str) -> bool {
    evs.iter()
        .any(|e| matches!(e, Ev::Error(m) if m.contains(needle)))
}

type PeerWs = WebSocketStream<tokio::net::TcpStream>;

/// What the room peer does after the challenge, the answer check and the ready ping.
#[derive(Clone)]
enum Script {
    /// Replay these envelopes, then pong, then echo what it reads into `got` and answer pings.
    Ready {
        early: Vec<Vec<u8>>,
        pong_pings: bool,
    },
    /// Never send the challenge.
    NoChallenge,
    /// Pong, then send one message of `total` bytes in two fragments.
    Fragmented { total: usize },
    /// Pong, then stop reading anything.
    StopReading,
}

struct Peer {
    url: String,
    auth: Arc<Mutex<Vec<Option<String>>>>,
    got: Arc<Mutex<Vec<Vec<u8>>>>,
    connections: Arc<AtomicUsize>,
}

async fn room_peer(script: Script, key: Vec<u8>) -> Peer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    let origin = format!("ws://{addr}");
    let auth = Arc::new(Mutex::new(Vec::new()));
    let got = Arc::new(Mutex::new(Vec::new()));
    let connections = Arc::new(AtomicUsize::new(0));
    let (auth_t, got_t, conns_t) = (
        Arc::clone(&auth),
        Arc::clone(&got),
        Arc::clone(&connections),
    );
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            conns_t.fetch_add(1, Ordering::SeqCst);
            let (auth, got, script, origin, key) = (
                Arc::clone(&auth_t),
                Arc::clone(&got_t),
                script.clone(),
                origin.clone(),
                key.clone(),
            );
            tokio::spawn(async move {
                // discipline-allow: suppression-reason tungstenite fixes this callback's Result type (its ErrorResponse)
                #[allow(clippy::result_large_err)]
                let cb = |req: &Request, resp: Response| {
                    assert_eq!(req.uri().path(), format!("/v1/account-room/{ACCT}"));
                    auth.lock().unwrap().push(
                        req.headers()
                            .get("authorization")
                            .map(|v| v.to_str().unwrap().to_owned()),
                    );
                    Ok(resp)
                };
                let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, cb).await else {
                    return;
                };
                serve_room(ws, script, &origin, &key, got).await;
            });
        }
    });
    Peer {
        url,
        auth,
        got,
        connections,
    }
}

async fn serve_room(
    mut ws: PeerWs,
    script: Script,
    origin: &str,
    key: &[u8],
    got: Arc<Mutex<Vec<Vec<u8>>>>,
) {
    if matches!(script, Script::NoChallenge) {
        std::future::pending::<()>().await;
    }
    let challenge = [9u8; 32];
    ws.send(Message::Binary(challenge.to_vec().into()))
        .await
        .unwrap();
    let Some(Ok(Message::Binary(ans))) = ws.next().await else {
        return;
    };
    assert_eq!(ans.len(), 128);
    let sign_pub: [u8; 32] = ans[..32].try_into().unwrap();
    crate::pen::identity::verify_ed25519(
        &sign_pub,
        &challenge_message(origin, ACCT, &challenge),
        &ans[32..96],
    )
    .expect("the answer signs the challenge for this origin and account");
    assert_eq!(&ans[96..], &*room_tag(ACCT, key));
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        return;
    };
    assert_eq!(t.as_str(), "ping");
    match script {
        Script::Ready { early, pong_pings } => {
            for e in early {
                ws.send(Message::Binary(e.into())).await.unwrap();
            }
            ws.send(Message::Text("pong".into())).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                match m {
                    Message::Text(t) if t.as_str() == "ping" && pong_pings => {
                        let _ = ws.send(Message::Text("pong".into())).await;
                    }
                    Message::Binary(b) => got.lock().unwrap().push(b.to_vec()),
                    _ => {}
                }
            }
        }
        Script::Fragmented { total } => {
            ws.send(Message::Text("pong".into())).await.unwrap();
            let half = total / 2;
            ws.send(Message::Frame(Frame::message(
                vec![0u8; half],
                OpCode::Data(Data::Binary),
                false,
            )))
            .await
            .unwrap();
            let _ = ws
                .send(Message::Frame(Frame::message(
                    vec![0u8; total - half],
                    OpCode::Data(Data::Continue),
                    true,
                )))
                .await;
            while let Some(Ok(_)) = ws.next().await {}
        }
        Script::StopReading => {
            ws.send(Message::Text("pong".into())).await.unwrap();
            std::future::pending::<()>().await;
        }
        Script::NoChallenge => unreachable!(),
    }
}

const TEST_POLICY: RelayCredentialPolicy = RelayCredentialPolicy {
    channel: ChannelTag::Release,
    allow_loopback_http: true,
};

fn subscribe(
    url: &str,
    rec: &Arc<Recorder>,
    entitlement: &str,
    timings: RoomTimings,
) -> Arc<AccountRoomSub> {
    Arc::new(
        AccountRoomSub::subscribe(
            &tokio::runtime::Handle::current(),
            &phone(),
            ACCT,
            &room_key(),
            url,
            entitlement,
            Arc::clone(rec) as Arc<dyn AccountRoomListener>,
            &TEST_POLICY,
            timings,
        )
        .expect("subscribe"),
    )
}

fn sealed(nodes: &[NodePresence]) -> Vec<u8> {
    RoomCipher::new(ACCT, &room_key())
        .unwrap()
        .seal(&msg("delta", nodes))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscription_replays_once_publishes_and_sends_the_bearer_only_on_the_upgrade() {
    let peer = room_peer(
        Script::Ready {
            early: vec![
                sealed(&[node("aaa", 1)]),
                sealed(&[node("bbb", 2)]),
                b"\x01garbage-not-a-frame-at-all".to_vec(),
            ],
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "ENT-SENTINEL", RoomTimings::default());
    rec.until("connected", |e| e.contains(&Ev::State("connected".into())))
        .await;
    // FIFO barrier: a publish round trip after the replay; every replay callback came before it.
    sub.publish_presence(&"b".repeat(26), "me", true, "")
        .await
        .expect("publish");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while peer.got.lock().unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the peer never got the publish"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    rec.until("the replay snapshot", |e| {
        e.iter().any(|x| matches!(x, Ev::Presence(_)))
    })
    .await;
    let evs = rec.all();
    let presences: Vec<&Ev> = evs
        .iter()
        .filter(|e| matches!(e, Ev::Presence(_)))
        .collect();
    assert_eq!(
        presences.len(),
        1,
        "one snapshot for the whole replay: {evs:?}"
    );
    let Ev::Presence(snap) = presences[0] else {
        unreachable!()
    };
    assert!(
        snap.contains("\"aaa\"") && snap.contains("\"bbb\""),
        "{snap}"
    );
    assert!(
        has_error(&evs, "malformed") || has_error(&evs, "decryption"),
        "a bad replayed frame is reported: {evs:?}"
    );
    let got = peer.got.lock().unwrap()[0].clone();
    let plain = RoomCipher::new(ACCT, &room_key())
        .unwrap()
        .open(&got)
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(v["type"], "delta");
    assert_eq!(v["nodes"][0]["nodeId"], "b".repeat(26));
    assert_eq!(
        *peer.auth.lock().unwrap(),
        vec![Some("Bearer ENT-SENTINEL".to_owned())]
    );
    assert!(matches!(
        sub.publish_presence("bad id", "", true, "").await,
        Err(RoomError::InvalidNodeId)
    ));
    assert!(matches!(
        sub.publish_presence(
            &"b".repeat(26),
            &"x".repeat(ACCOUNT_ROOM_MAX_MESSAGE),
            true,
            ""
        )
        .await,
        Err(RoomError::PayloadTooLarge)
    ));
    sub.stop();
    sub.stopped().await;
    let evs = rec.all();
    assert_eq!(evs.last(), Some(&Ev::State("stopped".into())));
    assert!(matches!(
        sub.publish_presence(&"b".repeat(26), "", true, "").await,
        Err(RoomError::Stopped)
    ));
    assert_eq!(
        sub.snapshot_json(),
        format!("{{\"accountId\":\"{ACCT}\",\"nodes\":[]}}"),
        "presence cleared on stop"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_bearer_without_an_entitlement_and_none_to_an_unapproved_relay() {
    let peer = room_peer(
        Script::Ready {
            early: vec![],
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    rec.until("connected", |e| e.contains(&Ev::State("connected".into())))
        .await;
    assert_eq!(*peer.auth.lock().unwrap(), vec![None]);
    sub.stop();
    let prod = RelayCredentialPolicy::production(ChannelTag::Release);
    for (url, ent) in [
        (peer.url.as_str(), "ENT"),
        ("https://evil.example", "ENT"),
        ("http://10.0.0.1:1", ""),
    ] {
        let r = AccountRoomSub::subscribe(
            &tokio::runtime::Handle::current(),
            &phone(),
            ACCT,
            &room_key(),
            url,
            ent,
            Arc::new(Recorder::default()),
            &prod,
            RoomTimings::default(),
        );
        assert!(
            matches!(
                r,
                Err(RoomError::OriginNotApproved) | Err(RoomError::InvalidRelayUrl)
            ),
            "{url}: {r:?}"
        );
    }
    assert_eq!(
        peer.connections.load(Ordering::SeqCst),
        1,
        "the refused subscriptions never connected"
    );
    for (acct, key) in [("..", room_key()), (ACCT, vec![0u8; 31])] {
        assert!(
            AccountRoomSub::subscribe(
                &tokio::runtime::Handle::current(),
                &phone(),
                acct,
                &key,
                &peer.url,
                "",
                Arc::new(Recorder::default()),
                &TEST_POLICY,
                RoomTimings::default()
            )
            .is_err()
        );
    }
}

fn short(auth: u64, ping: u64, pong: u64, publish: u64) -> RoomTimings {
    RoomTimings {
        auth_timeout: Duration::from_millis(auth),
        ping_every: Duration::from_millis(ping),
        pong_timeout: Duration::from_millis(pong),
        publish_timeout: Duration::from_millis(publish),
        min_backoff: Duration::from_secs(30),
        max_backoff: Duration::from_secs(30),
        stable_after: Duration::from_secs(5),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_authentication_ends_at_the_auth_deadline() {
    let peer = room_peer(Script::NoChallenge, room_key()).await;
    let rec = Arc::new(Recorder::default());
    // The deadline under test may only fire late, never early; the others stay long.
    let sub = subscribe(&peer.url, &rec, "", short(200, 60_000, 60_000, 60_000));
    rec.until("the auth timeout", |e| {
        has_error(e, "authentication timed out")
    })
    .await;
    assert!(!rec.all().contains(&Ev::State("connected".into())));
    sub.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn more_than_256_early_frames_end_the_connection() {
    let early: Vec<Vec<u8>> = (0..257).map(|_| sealed(&[node("aaa", 1)])).collect();
    let peer = room_peer(
        Script::Ready {
            early,
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    rec.until("the early cap", |e| {
        has_error(e, "early frame buffer limit")
    })
    .await;
    assert!(!rec.all().contains(&Ev::State("connected".into())));
    sub.stop();
    let ok: Vec<Vec<u8>> = (0..256)
        .map(|i| sealed(&[node(&format!("n{i:03}"), i)]))
        .collect();
    let peer = room_peer(
        Script::Ready {
            early: ok,
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    rec.until("one snapshot of 256", |e| {
        e.iter()
            .any(|x| matches!(x, Ev::Presence(s) if s.contains("n255")))
    })
    .await;
    assert_eq!(
        rec.all()
            .iter()
            .filter(|e| matches!(e, Ev::Presence(_)))
            .count(),
        1
    );
    sub.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_that_stops_answering_pings_fails_the_pong_deadline() {
    let peer = room_peer(
        Script::Ready {
            early: vec![],
            pong_pings: false,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", short(10_000, 50, 100, 10_000));
    rec.until("the pong timeout", |e| has_error(e, "pong timeout"))
        .await;
    sub.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_message_in_small_fragments_is_refused() {
    let peer = room_peer(
        Script::Fragmented {
            total: ACCOUNT_ROOM_READ_LIMIT + 1,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    // The error follows the state, so waiting for the state alone can be too early.
    rec.until("the size refusal", |e| {
        e.contains(&Ev::State("connected".into()))
            && e.contains(&Ev::State("disconnected".into()))
            && (has_error(e, "too long") || has_error(e, "Space limit"))
    })
    .await;
    sub.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_publish_to_a_peer_that_stopped_reading_ends_at_the_publish_deadline() {
    let peer = room_peer(Script::StopReading, room_key()).await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", short(10_000, 60_000, 60_000, 200));
    rec.until("connected", |e| e.contains(&Ev::State("connected".into())))
        .await;
    let name = "x".repeat(60_000);
    let mut outcome = Ok(());
    for _ in 0..2_000 {
        outcome = sub.publish_presence(&"b".repeat(26), &name, true, "").await;
        if outcome.is_err() {
            break;
        }
    }
    assert!(
        matches!(outcome, Err(RoomError::WriteTimeout)),
        "{outcome:?}"
    );
    sub.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_pauses_and_foreground_reconnects() {
    let peer = room_peer(
        Script::Ready {
            early: vec![],
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    rec.until("connected", |e| e.contains(&Ev::State("connected".into())))
        .await;
    sub.update_network_state("background").unwrap();
    rec.until("paused", |e| e.contains(&Ev::State("paused".into())))
        .await;
    assert_eq!(sub.network_state(), NetworkState::Background);
    assert!(matches!(
        sub.publish_presence(&"b".repeat(26), "", true, "").await,
        Err(RoomError::NotConnected)
    ));
    sub.update_network_state("foreground").unwrap();
    rec.until("connected again", |e| {
        count(e, &Ev::State("connected".into())) == 2
    })
    .await;
    assert_eq!(peer.connections.load(Ordering::SeqCst), 2);
    assert!(sub.update_network_state("airplane").is_err());
    sub.stop();
    assert!(matches!(
        sub.update_network_state("wifi"),
        Err(RoomError::Stopped)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_from_inside_a_callback_ends_everything_and_nothing_follows_but_stopped() {
    let peer = room_peer(
        Script::Ready {
            early: vec![sealed(&[node("aaa", 1)])],
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    *rec.stop_on_presence.lock().unwrap() = Some(Arc::clone(&sub));
    rec.until("stopped", |e| e.contains(&Ev::State("stopped".into())))
        .await;
    let evs = rec.all();
    let at = evs
        .iter()
        .position(|e| matches!(e, Ev::Presence(_)))
        .unwrap();
    assert_eq!(&evs[at + 1..], &[Ev::State("stopped".into())], "{evs:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_during_connect_ends_the_subscription() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let held = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
        drop(tcp);
    });
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&url, &rec, "", RoomTimings::default());
    rec.until("connecting", |e| {
        e.contains(&Ev::State("connecting".into()))
    })
    .await;
    sub.stop();
    sub.stopped().await;
    assert_eq!(rec.all().last(), Some(&Ev::State("stopped".into())));
    held.abort();
}

#[test]
fn a_publish_is_written_only_while_its_caller_waits_and_before_its_deadline() {
    let now = tokio::time::Instant::now();
    let later = now + Duration::from_secs(5);
    assert!(subscription::publish_still_wanted(later, false, now));
    assert!(
        !subscription::publish_still_wanted(later, true, now),
        "the caller gave up"
    );
    assert!(
        !subscription::publish_still_wanted(now, false, now),
        "the deadline passed while it waited"
    );
    assert!(!subscription::publish_still_wanted(now, false, later));
}

#[tokio::test]
async fn the_auth_frames_are_written_and_read_below_tungstenite() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut a, mut b) = tokio::io::duplex(4096);
    let payload: Vec<u8> = (0..128u8).collect();
    subscription::write_masked_binary(&mut a, &payload)
        .await
        .unwrap();
    let mut frame = vec![0u8; 2 + 2 + 4 + 128];
    b.read_exact(&mut frame).await.unwrap();
    assert_eq!(
        &frame[..4],
        &[0x82, 0x80 | 126, 0, 128],
        "final binary, masked, 16-bit length"
    );
    let mask = [frame[4], frame[5], frame[6], frame[7]];
    let unmasked: Vec<u8> = frame[8..]
        .iter()
        .enumerate()
        .map(|(i, x)| x ^ mask[i % 4])
        .collect();
    assert_eq!(unmasked, payload);
    b.write_all(&[0x82, 32]).await.unwrap();
    b.write_all(&[7u8; 32]).await.unwrap();
    assert_eq!(
        subscription::read_challenge_frame(&mut a).await.unwrap(),
        [7u8; 32]
    );
    for bad in [
        vec![0x81u8, 32],
        vec![0x02, 32],
        vec![0x82, 31],
        vec![0x82, 0x80 | 32],
    ] {
        let (mut a, mut b) = tokio::io::duplex(4096);
        b.write_all(&bad).await.unwrap();
        b.write_all(&[0u8; 40]).await.unwrap();
        assert!(
            matches!(
                subscription::read_challenge_frame(&mut a).await,
                Err(RoomError::MalformedChallenge)
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn room_key_answers_must_be_objects_with_a_positive_epoch() {
    assert!(matches!(
        parse_room_key_answer(200, br#"["a","m","k"]"#),
        Err(RoomError::MalformedRoomKey)
    ));
    assert!(matches!(
        parse_room_key_answer(
            200,
            br#"{"accountId":"a","meshId":"m","epoch":0,"roomKey":"k"}"#
        ),
        Err(RoomError::MalformedRoomKey)
    ));
}

/// A listener whose presence call blocks, to prove that stop waits for it.
struct Slow {
    rec: Recorder,
    entered: AtomicBool,
    finished: AtomicBool,
}

impl AccountRoomListener for Slow {
    fn on_presence(&self, s: String) {
        self.entered.store(true, Ordering::SeqCst);
        // discipline-allow: test-fixed-sleep a listener call that stays in flight while stop runs (the barrier under test)
        std::thread::sleep(Duration::from_millis(300));
        self.finished.store(true, Ordering::SeqCst);
        self.rec.on_presence(s);
    }
    fn on_state(&self, s: String) {
        self.rec.on_state(s);
    }
    fn on_error(&self, m: String) {
        self.rec.on_error(m);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_returns_only_after_a_listener_call_in_flight_and_every_waiter_wakes() {
    let peer = room_peer(
        Script::Ready {
            early: vec![sealed(&[node("aaa", 1)])],
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let slow = Arc::new(Slow {
        rec: Recorder::default(),
        entered: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let sub = Arc::new(
        AccountRoomSub::subscribe(
            &tokio::runtime::Handle::current(),
            &phone(),
            ACCT,
            &room_key(),
            &peer.url,
            "",
            Arc::clone(&slow) as Arc<dyn AccountRoomListener>,
            &TEST_POLICY,
            RoomTimings::default(),
        )
        .unwrap(),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !slow.entered.load(Ordering::SeqCst) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the presence call never started"
        );
        tokio::task::yield_now().await;
    }
    let waiters: Vec<_> = (0..3)
        .map(|_| {
            let s = Arc::clone(&sub);
            tokio::spawn(async move { s.stopped().await })
        })
        .collect();
    let stoppers: Vec<_> = (0..2)
        .map(|_| {
            let (s, slow) = (Arc::clone(&sub), Arc::clone(&slow));
            tokio::task::spawn_blocking(move || {
                s.stop();
                slow.finished.load(Ordering::SeqCst)
            })
        })
        .collect();
    for s in stoppers {
        assert!(
            s.await.unwrap(),
            "a stop returned while the listener call was still running"
        );
    }
    for w in waiters {
        tokio::time::timeout(Duration::from_secs(10), w)
            .await
            .expect("every waiter wakes")
            .unwrap();
    }
    let evs = slow.rec.all();
    assert_eq!(evs.last(), Some(&Ev::State("stopped".into())), "{evs:?}");
    sub.stopped().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_stopped_call_returns_after_the_final_callback_already_ran() {
    let peer = room_peer(
        Script::Ready {
            early: vec![],
            pong_pings: true,
        },
        room_key(),
    )
    .await;
    let rec = Arc::new(Recorder::default());
    let sub = subscribe(&peer.url, &rec, "", RoomTimings::default());
    rec.until("connected", |e| e.contains(&Ev::State("connected".into())))
        .await;
    sub.stop();
    // The final "stopped" ran with no stopped() waiter subscribed yet.
    rec.until("the final stopped", |e| {
        e.contains(&Ev::State("stopped".into()))
    })
    .await;
    tokio::time::timeout(Duration::from_secs(10), sub.stopped())
        .await
        .expect("a stopped() call after the end returns");
    tokio::time::timeout(Duration::from_secs(10), sub.stopped())
        .await
        .expect("and so does every later one");
}
