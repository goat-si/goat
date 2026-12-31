// discipline-allow: test-bloat-ratio it also covers goat2-host-mesh/src/chrome_relay.rs and the bridge session
//! A fake Pen node on a real control socket. The bridge, the broker and the encryption are the real ones.

use std::path::Path;

use goat2_host_screen::chrome_bridge::broker::ChromeBridgeBroker;
use goat2_host_screen::chrome_bridge::ws_bridge::Closed;
use goat2_pen_proto::identity::{PenIdentity, base32_id, encode_b64url};
use goat2_pen_proto::noise::{
    InitiatorHandshake, KIND_SESSION, NoiseSession, PqMode, SessionPayload,
};
use goat2_pen_proto::tokens::service::{
    client_identity_line, decode_key32, service_challenge_line, service_identity_line, service_mac,
};
use goat2_pen_proto::wire::ChannelTag;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::net::UnixListener;

use super::*;

const EXTENSION: &str = "abcdefghijklmnopabcdefghijklmnop";
const MESH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Reports each line of the service's registration, and null when it ends.
fn fake_node(data_dir: &Path, node_key: String) -> mpsc::UnboundedReceiver<Value> {
    std::fs::create_dir_all(data_dir.join("pen")).unwrap();
    std::fs::write(data_dir.join("pen/channel"), "release\n").unwrap();
    let socket = UnixListener::bind(data_dir.join("pen/control.sock")).unwrap();
    let (seen, lines) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = socket.accept().await {
            let (seen, node_key) = (seen.clone(), node_key.clone());
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                let (mut line, mut registered) = (String::new(), false);
                while stream.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let op: Value = serde_json::from_str(&line).unwrap();
                    line.clear();
                    let answer = match op["op"].as_str().unwrap() {
                        "watch.snapshot" => json!({
                            "t": "snapshot", "gen": 1, "mesh": MESH, "self": NODE, "revoked": [],
                            "members": [{ "nodeId": NODE, "noisePub": node_key, "name": "here", "online": true }],
                            "relays": [{ "url": "wss://relay.example", "uplink": "up" }],
                        }),
                        "service.register" => {
                            json!({ "t": "registered", "id": "r1", "name": op["name"], "port": op["port"] })
                        }
                        _ => json!({ "t": "clients", "gen": op["gen"] }),
                    };
                    if op["op"] != "watch.snapshot" {
                        registered = true;
                        seen.send(op).unwrap();
                    }
                    let answer = format!("{answer}\n");
                    stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
                }
                if registered {
                    let _ = seen.send(Value::Null);
                }
            });
        }
    });
    lines
}

/// A stream that Pen delivers for the listed `browser`.
struct Relayed(TcpStream);

impl Relayed {
    async fn open(registered: &Value, browser: &PenIdentity) -> Self {
        let port = registered["port"].as_u64().unwrap() as u16;
        let key = decode_key32(registered["key"].as_str().unwrap()).unwrap();
        let mut stream = BufReader::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
        let nd = [7; 32];
        let hello = service_challenge_line(&nd);
        stream.get_mut().write_all(hello.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_line(&mut answer).await.unwrap();
        let ng = decode_key32(answer.split(' ').next().unwrap()).unwrap();
        let noise = browser.noise_pub_b64();
        let id = base32_id(browser.noise_pub());
        let who = client_identity_line(MESH, NODE, &id, &noise, "goat2-chrome", false).unwrap();
        let proof = service_mac(&key, "goat2-pen-svc/1 pen", &[&nd, &ng, who.as_bytes()]);
        let line = service_identity_line(who.as_bytes(), &proof);
        stream.get_mut().write_all(&line).await.unwrap();
        Self(stream.into_inner())
    }

    async fn send(&mut self, message: &[u8]) {
        let len = (message.len() as u32).to_be_bytes();
        self.0
            .write_all(&[&len[..], message].concat())
            .await
            .unwrap();
    }

    /// The next message, or the close code.
    async fn next(&mut self) -> Result<Vec<u8>, u16> {
        match self.0.read_u32().await.unwrap() {
            0 => Err(self.0.read_u16().await.unwrap()),
            len => {
                let mut message = vec![0; len as usize];
                self.0.read_exact(&mut message).await.unwrap();
                Ok(message)
            }
        }
    }

    async fn handshake(&mut self, host: [u8; 32], key: &PenIdentity) -> Result<NoiseSession, u16> {
        let mut payload = SessionPayload::service("x", false);
        (payload.stream, payload.name) = ("chrome".into(), None);
        let responder = format!("chrome-ws:{EXTENSION}");
        let (initiator, message1) = InitiatorHandshake::start(
            ChannelTag::Release,
            KIND_SESSION,
            &responder,
            host,
            key,
            None,
            &payload,
            PqMode::Off,
            false,
        )
        .unwrap();
        self.send(&message1).await;
        let (records, session) = initiator
            .read_message2(&self.next().await?)
            .unwrap()
            .confirm()
            .unwrap();
        for record in records {
            self.send(&record).await;
        }
        Ok(session)
    }
}

#[tokio::test]
async fn a_paired_browser_comes_over_pen_with_its_own_key_only() {
    // Waits for events that a regression would never send.
    tokio::time::timeout(Duration::from_secs(60), over_pen())
        .await
        .expect("an event never came");
}

async fn over_pen() {
    let dir = tempfile::Builder::new()
        .prefix("w")
        .tempdir_in("/tmp")
        .unwrap();
    let _broker = ChromeBridgeBroker::start(dir.path(), "0.1.0").unwrap();
    let [host, node, browser, other] = std::array::from_fn(|_| PenIdentity::generate().unwrap());
    let paired = |key: &PenIdentity, instance: &str| {
        json!({
            "id": base32_id(key.noise_pub()), "extensionId": EXTENSION, "noisePub": key.noise_pub_b64(),
            "instanceId": instance.repeat(32), "pairedAtMs": 1,
        })
    };
    let settings = json!({
        "enabled": true, "remote": true, "hostKey": encode_b64url(host.noise_priv()),
        "browsers": [paired(&browser, "1"), paired(&other, "2")],
    });
    let path = dir.path().join("chrome-bridge/ws.json");
    goat2_host_kit::durable_fs::write_json_atomic_private(&path, &settings, false).unwrap();
    let mut node_sees = fake_node(dir.path(), node.noise_pub_b64());
    let served = super::super::tests::serve(dir.path(), None).await;

    let registered = node_sees.recv().await.unwrap();
    assert_eq!(registered["name"], "goat2-chrome");
    let clients = node_sees.recv().await.unwrap()["clients"].clone();
    let listed = |key: &PenIdentity| json!({ "id": base32_id(key.noise_pub()), "noisePub": key.noise_pub_b64() });
    assert_eq!(clients, json!([listed(&browser), listed(&other)]));

    // The route comes first, then what the broker says.
    let mut stream = Relayed::open(&registered, &browser).await;
    let mut session = stream.handshake(*host.noise_pub(), &browser).await.unwrap();
    let hello = json!({
        "v": 1, "t": "hello", "extensionId": EXTENSION, "extensionVersion": "0.1.0", "protocolVersion": 1,
        "browserFamily": "chrome", "chromeVersion": "140", "instanceId": "1".repeat(32), "profileLabel": "",
        "clientNonce": "abcdefghijklmnop",
    });
    let hello = [&[1], hello.to_string().as_bytes()].concat();
    stream
        .send(&session.send.encrypt_record(&hello).unwrap())
        .await;
    let route = session
        .recv
        .decrypt_record(&stream.next().await.unwrap())
        .unwrap();
    let expected = json!({ "nodeId": NODE, "noisePub": node.noise_pub_b64(), "relays": ["wss://relay.example"] });
    assert_eq!(
        (
            route[0],
            serde_json::from_slice::<Value>(&route[1..]).unwrap()
        ),
        (2, expected)
    );
    let frame = session
        .recv
        .decrypt_record(&stream.next().await.unwrap())
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&frame[1..]).unwrap()["t"],
        "auth.challenge"
    );

    // Neither another paired browser's key nor a pairing works on this browser's stream, and the code stays unspent.
    let mut crossed = Relayed::open(&registered, &browser).await;
    assert_eq!(
        crossed.handshake(*host.noise_pub(), &other).await.err(),
        Some(4401)
    );
    served.act("pair").await;
    // A spent code would answer 4403 the second time.
    for _ in 0..2 {
        let mut pairs = Relayed::open(&registered, &browser).await;
        pairs.send(&[&[0x10][..], &[0; 48]].concat()).await;
        assert_eq!(pairs.next().await, Err(4400));
    }

    // One browser's bad openings lock out itself, and no other.
    for _ in 0..40 {
        let mut bad = Relayed::open(&registered, &other).await;
        bad.send(&[0xff]).await;
        if bad.next().await == Err(4429) {
            break;
        }
    }
    let mut locked = Relayed::open(&registered, &other).await;
    assert_eq!(
        locked.handshake(*host.noise_pub(), &other).await.err(),
        Some(4429)
    );
    let mut again = Relayed::open(&registered, &browser).await;
    assert!(again.handshake(*host.noise_pub(), &browser).await.is_ok());

    // Its own switch ends remote use, and only that.
    assert_eq!(
        served.act("disableRemote").await["remote"],
        json!({ "enabled": false, "error": null })
    );
    let last = session.recv.decrypt_record(&stream.next().await.unwrap());
    assert_eq!(last.unwrap(), b"false", "forget the address");
    assert_eq!(stream.next().await, Err(4410));
    assert_eq!(node_sees.recv().await, Some(Value::Null));
    assert_eq!(served.ask("", "token", None).await.1["listening"], true);
    served.act("disable").await;
    let refused = served
        .ask("", "token", Some(json!({ "action": "enableRemote" })))
        .await;
    assert_eq!(
        (refused.0, &refused.1["error"]["code"]),
        (409, &json!("cannot_change"))
    );
    served.act("enable").await;
    served.act("enableRemote").await;
    let registered = node_sees.recv().await.unwrap();
    node_sees.recv().await.unwrap();
    let mut stream = Relayed::open(&registered, &browser).await;
    let mut session = stream.handshake(*host.noise_pub(), &browser).await.unwrap();
    stream
        .send(&session.send.encrypt_record(&hello).unwrap())
        .await;
    for _ in ["route", "auth.challenge"] {
        let record = stream.next().await.unwrap();
        session.recv.decrypt_record(&record).unwrap();
    }

    // A removal reaches the node and ends the open stream. Without browsers the service is gone.
    let remove =
        |key: &PenIdentity| Some(json!({ "action": "remove", "id": base32_id(key.noise_pub()) }));
    served.ask("", "token", remove(&browser)).await;
    let last = session.recv.decrypt_record(&stream.next().await.unwrap());
    assert_eq!(last.unwrap(), b"false");
    assert_eq!(stream.next().await, Err(4410));
    assert_eq!(
        node_sees.recv().await.unwrap()["clients"],
        json!([listed(&other)])
    );
    served.ask("", "token", remove(&other)).await;
    assert_eq!(node_sees.recv().await, Some(Value::Null));
}

#[tokio::test]
async fn a_browser_that_left_during_a_write_ends_quietly() {
    let (tx, browser) = tokio::io::duplex(8);
    let mut tx = Box::pin(messages_to(tx));
    drop(browser);
    for out in [
        Outgoing::Message(vec![0; 64]),
        Outgoing::Message(vec![0]),
        Outgoing::Close(Closed::Ended),
    ] {
        tx.send(out).await.unwrap();
    }
}
