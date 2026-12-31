use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{InitiatorHandshake, SessionPayload};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};

use super::super::PROTOCOL;
use super::super::cpace::{self, Cpace};
use super::*;
use crate::chrome_bridge::auth::{ShimAuthPreamble, read_bridge_secret, write_fresh_bridge_secret};
use crate::chrome_bridge::ipc::{IpcListener, IpcStream};

const EXTENSION: &str = "abcdefghijklmnopabcdefghijklmnop";
const INSTANCE: &str = "0123456789abcdef0123456789abcdef";

/// A data folder with the broker's socket, so that a test sees exactly what reaches the broker.
struct Host {
    dir: tempfile::TempDir,
    bridge: Arc<WsBridge>,
    broker: IpcListener,
}

fn host() -> Host {
    let dir = tempfile::Builder::new().prefix("w").tempdir().unwrap();
    write_fresh_bridge_secret(dir.path()).unwrap();
    let broker = IpcListener::bind(dir.path()).unwrap();
    let bridge = Arc::new(WsBridge::open(dir.path()).unwrap());
    bridge.set_enabled(true).unwrap();
    Host {
        dir,
        bridge,
        broker,
    }
}

impl Host {
    /// The hello the broker got, after the preamble proved the extension.
    async fn broker_hello(&mut self) -> (IpcStream, Value) {
        let mut stream = self.broker.accept().await.unwrap();
        let secret = read_bridge_secret(self.dir.path()).unwrap();
        let preamble = read_frame_async(&mut stream, 4096).await.unwrap();
        let preamble: ShimAuthPreamble = serde_json::from_slice(&preamble).unwrap();
        assert_eq!(preamble.verify(&secret).unwrap(), EXTENSION);
        let hello = read_frame_async(&mut stream, 4096).await.unwrap();
        (stream, serde_json::from_slice(&hello).unwrap())
    }

    fn broker_untouched(&mut self) -> bool {
        futures_util::FutureExt::now_or_never(self.broker.accept()).is_none()
    }
}

fn hello(instance: &str) -> Vec<u8> {
    let hello = json!({
        "v": 1, "t": "hello", "extensionId": EXTENSION, "extensionVersion": "0.1.0", "protocolVersion": 1,
        "browserFamily": "chrome", "chromeVersion": "140", "instanceId": instance, "profileLabel": "",
        "clientNonce": "abcdefghijklmnop",
    });
    serde_json::to_vec(&hello).unwrap()
}

/// The extension's end of one connection, speaking what the TypeScript Pen client speaks: no ML-KEM and no rekey offer.
struct Browser {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    rx: mpsc::UnboundedReceiver<Outgoing>,
    host_pub: [u8; 32],
}

impl Browser {
    fn connect(host: &Host) -> Self {
        let (tx, from_browser) = mpsc::unbounded_channel();
        let (to_browser, rx) = mpsc::unbounded_channel();
        let from_browser = Box::pin(futures_util::stream::unfold(from_browser, |mut rx| async {
            rx.recv().await.map(|message| (message, rx))
        }));
        let to_browser = Box::pin(futures_util::sink::unfold(
            to_browser,
            |tx, out| async move { tx.send(out).map(|()| tx).map_err(drop) },
        ));
        let bridge = host.bridge.clone();
        tokio::spawn(async move {
            let place = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
            let deadline = tokio::time::Instant::now() + super::super::OPEN_TIMEOUT;
            bridge
                .serve(EXTENSION, None, deadline, place, to_browser, from_browser)
                .await;
        });
        Self {
            tx,
            rx,
            host_pub: *host.bridge.identity.noise_pub(),
        }
    }

    fn send(&self, message: Vec<u8>) {
        self.tx.send(message).unwrap();
    }

    async fn next(&mut self) -> Vec<u8> {
        match self.rx.recv().await.unwrap() {
            Outgoing::Message(message) => message,
            Outgoing::Close(why) => panic!("closed: {why:?}"),
        }
    }

    async fn closed(&mut self) -> Closed {
        let why = async {
            loop {
                if let Outgoing::Close(why) = self.rx.recv().await.unwrap() {
                    return why;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), why)
            .await
            .expect("the connection stays open")
    }

    /// CPace as the initiator. The psk is right only when the code was.
    async fn pair(&mut self, code: &str) -> [u8; 32] {
        let (sid, ya) = ([7u8; 16], Scalar::from(11u64));
        let input = |adb| Cpace {
            code: code.as_bytes(),
            channel: PROTOCOL.as_bytes(),
            sid: &sid,
            ada: EXTENSION.as_bytes(),
            adb,
        };
        let share = (cpace::generator(&input(&[])) * ya).compress().to_bytes();
        self.send([&[PAIR][..], &sid, &share].concat());
        let reply = self.next().await;
        let (yb, host_pub) = reply[1..].split_at(32);
        assert_eq!(host_pub, self.host_pub);
        let shared: RistrettoPoint = CompressedRistretto::from_slice(yb)
            .unwrap()
            .decompress()
            .unwrap()
            * ya;
        let key = cpace::key(&input(host_pub), &shared, &share, yb).unwrap();
        key[..32].try_into().unwrap()
    }

    fn message1(&self, key: &PenIdentity, psk: Option<[u8; 32]>) -> (InitiatorHandshake, Vec<u8>) {
        let mut payload = SessionPayload::service("x", false);
        payload.stream = STREAM.into();
        payload.name = None;
        let kind = if psk.is_some() {
            KIND_JOIN
        } else {
            KIND_SESSION
        };
        let responder = format!("chrome-ws:{EXTENSION}");
        InitiatorHandshake::start(
            ChannelTag::Release,
            kind,
            &responder,
            self.host_pub,
            key,
            psk,
            &payload,
            PqMode::Off,
            false,
        )
        .unwrap()
    }

    /// A whole handshake and the hello.
    async fn open(
        &mut self,
        key: &PenIdentity,
        psk: Option<[u8; 32]>,
        instance: &str,
    ) -> NoiseSession {
        let (initiator, message1) = self.message1(key, psk);
        self.send(message1);
        let (records, mut session) = initiator
            .read_message2(&self.next().await)
            .unwrap()
            .confirm()
            .unwrap();
        records.into_iter().for_each(|record| self.send(record));
        self.send(
            session
                .send
                .encrypt_record(&[&[1], hello(instance).as_slice()].concat())
                .unwrap(),
        );
        session
    }
}

async fn paired(host: &mut Host) -> PenIdentity {
    let key = PenIdentity::generate().unwrap();
    let mut browser = Browser::connect(host);
    let psk = browser.pair(&host.bridge.new_code().unwrap()).await;
    browser.open(&key, Some(psk), INSTANCE).await;
    host.broker_hello().await;
    key
}

#[tokio::test]
async fn a_paired_browser_reaches_the_broker_again_without_a_code() {
    let mut host = host();
    let key = paired(&mut host).await;
    // As after a restart of the host.
    host.bridge = Arc::new(WsBridge::open(host.dir.path()).unwrap());
    let mut browser = Browser::connect(&host);
    let mut session = browser.open(&key, None, INSTANCE).await;
    let (mut broker, hello) = host.broker_hello().await;
    assert_eq!(hello["instanceId"], INSTANCE);

    let route = session.recv.decrypt_record(&browser.next().await).unwrap();
    assert_eq!(route, b"\x02false", "no remote use");
    let large = vec![b'x'; 200_000];
    write_frame_async(&mut broker, &large, MAX_HOST_FRAME_BYTES)
        .await
        .unwrap();
    let mut joined = Vec::new();
    while joined.len() < large.len() {
        let plain = session.recv.decrypt_record(&browser.next().await).unwrap();
        joined.extend_from_slice(&plain[1..]);
        assert_eq!(plain[0] == 1, joined.len() == large.len());
    }
    assert_eq!(joined, large);
    for part in [&b"\x00one "[..], b"\x01two"] {
        browser.send(session.send.encrypt_record(part).unwrap());
    }
    assert_eq!(read_frame_async(&mut broker, 64).await.unwrap(), b"one two");

    // Off and on again before the session could look at either.
    host.bridge.set_remote(true).unwrap();
    host.bridge.set_route(Ok("{}".into()));
    let route = session.recv.decrypt_record(&browser.next().await).unwrap();
    assert_eq!(route, b"{}");
    host.bridge.set_enabled(false).unwrap();
    host.bridge.set_enabled(true).unwrap();
    let route = session.recv.decrypt_record(&browser.next().await).unwrap();
    assert_eq!(route, b"false", "told inside the encryption");
    assert_eq!(browser.closed().await, Closed::Removed);
    let mut browser = Browser::connect(&host);
    browser.open(&key, None, INSTANCE).await;
    let _broker = host.broker_hello().await;

    // Removing it ends the open session, and its key no longer opens another.
    let id = host.bridge.browsers()[0].id.clone();
    assert!(host.bridge.remove(&id).unwrap());
    assert_eq!(browser.closed().await, Closed::Removed);
    let mut again = Browser::connect(&host);
    again.send(again.message1(&key, None).1);
    assert_eq!(again.closed().await, Closed::NotPaired);
}

#[tokio::test]
async fn a_code_works_once_and_only_through_its_own_exchange() {
    let mut host = host();
    let key = PenIdentity::generate().unwrap();
    let guess = host.bridge.new_code().unwrap();
    let wrong = if guess == "AAAAAA" {
        "BBBBBB"
    } else {
        "AAAAAA"
    };
    let mut browser = Browser::connect(&host);
    let psk = browser.pair(wrong).await;
    let (initiator, message1) = browser.message1(&key, Some(psk));
    browser.send(message1);
    assert!(initiator.read_message2(&browser.next().await).is_err());

    // The right code after a wrong guess, a message kind that ignores the code, and shares that are no point.
    let mut late = Browser::connect(&host);
    late.send([&[PAIR][..], &[0; 48]].concat());
    assert_eq!(late.closed().await, Closed::NoCode);
    let code = host.bridge.new_code().unwrap();
    let mut skips = Browser::connect(&host);
    skips.pair(&code).await;
    skips.send(skips.message1(&key, None).1);
    assert_eq!(skips.closed().await, Closed::Protocol);
    host.bridge.new_code().unwrap();
    for expected in [Closed::Protocol, Closed::NoCode] {
        let mut invalid = Browser::connect(&host);
        invalid.send([&[PAIR][..], &[0; 48]].concat());
        assert_eq!(invalid.closed().await, expected);
    }
    assert!(host.bridge.browsers().is_empty() && host.broker_untouched());
}

#[tokio::test]
async fn turning_off_or_removing_beats_a_handshake_in_progress() {
    let mut host = host();
    let key = paired(&mut host).await;
    let id = host.bridge.browsers()[0].id.clone();
    for pairing in [true, false] {
        let mut browser = Browser::connect(&host);
        let psk = match pairing {
            true => Some(browser.pair(&host.bridge.new_code().unwrap()).await),
            false => None,
        };
        let other = PenIdentity::generate().unwrap();
        let (initiator, message1) = browser.message1(if pairing { &other } else { &key }, psk);
        browser.send(message1);
        let message2 = browser.next().await;
        if pairing {
            host.bridge.set_enabled(false).unwrap();
            host.bridge.set_enabled(true).unwrap();
        } else {
            host.bridge.remove(&id).unwrap();
        }
        let (records, mut session) = initiator
            .read_message2(&message2)
            .unwrap()
            .confirm()
            .unwrap();
        records.into_iter().for_each(|record| browser.send(record));
        let hello = [&[1], hello(INSTANCE).as_slice()].concat();
        let _ = browser
            .tx
            .send(session.send.encrypt_record(&hello).unwrap());
        let expected = if pairing {
            Closed::Removed
        } else {
            Closed::NotPaired
        };
        assert_eq!(browser.closed().await, expected);
        assert_eq!(host.bridge.browsers().len(), usize::from(pairing));
    }
    assert!(host.broker_untouched());
}

#[tokio::test]
async fn a_replay_or_another_profiles_key_never_reaches_the_broker() {
    let mut host = host();
    let key = paired(&mut host).await;
    let mut first = Browser::connect(&host);
    let (initiator, message1) = first.message1(&key, None);
    first.send(message1.clone());
    let message2 = first.next().await;
    let (records, _) = initiator
        .read_message2(&message2)
        .unwrap()
        .confirm()
        .unwrap();
    let mut replay = Browser::connect(&host);
    replay.send(message1);
    assert_ne!(replay.next().await, message2);
    replay.send(records[0].clone());
    assert_eq!(replay.closed().await, Closed::Protocol);

    let native = format!("aaaaaaaa{}", &INSTANCE[8..]);
    let pairs = json!({ "version": 1, "pairs": { format!("{EXTENSION}:{native}"): "x" } });
    std::fs::write(
        host.dir
            .path()
            .join("chrome-bridge")
            .join(PAIR_STORE_FILENAME),
        pairs.to_string(),
    )
    .unwrap();
    for taken in [INSTANCE, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"] {
        let mut other = Browser::connect(&host);
        let psk = other.pair(&host.bridge.new_code().unwrap()).await;
        let instance = format!("{}{}", &taken[..8], "f".repeat(24));
        other
            .open(&PenIdentity::generate().unwrap(), Some(psk), &instance)
            .await;
        assert_eq!(other.closed().await, Closed::NotPaired);
    }
    assert!(host.broker_untouched());
}

#[tokio::test]
async fn repeated_failures_are_refused_before_any_work() {
    let host = host();
    for attempt in 0..=MAX_FAILURES_PER_MINUTE {
        let mut browser = Browser::connect(&host);
        browser.send(vec![0xff]);
        let expected = if attempt < MAX_FAILURES_PER_MINUTE {
            Closed::Protocol
        } else {
            Closed::Busy
        };
        assert_eq!(browser.closed().await, expected);
    }
}
