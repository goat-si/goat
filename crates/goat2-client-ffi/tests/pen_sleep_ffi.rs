//! L2-C-wire: the sleep ingress FFI (src/pen_sleep_ffi.rs) end to end in process. Handle lifecycle and owners, Go
//! interop through the exports, N1 undo calls, and the relay pull, ACK and post against a loopback fake relay that
//! rebuilds Go's canonical messages (SleepIngress{Pull,Ack,Post}Message of the deleted Go phone client) and verifies every
//! signature under the phone signer of the Go conformance vector
//! pen/conformance-vectors/05-identity-login.json phoneFromNoiseKey.
//!
//! The handle registry is process-wide, so the tests run one at a time.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use goat2_client_ffi::*;
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_b64url, encode_b64url, verify_ed25519,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Go conformance vector phoneFromNoiseKey: noise key 0x7a x 32 and the Ed25519 key Go derives from it.
const PHONE_NOISE_HEX_BYTE: u8 = 0x7a;
const GO_PHONE_SIGN_PUB: &str = "FeODgH1Mp-OPwwJK5mMFPq9Jjgdbu2UNrSKmCN8qNYI";
const ACCOUNT: &str = "acct_l2c";
const DEVICE: &str = "dev-1";

fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn phone_noise() -> String {
    encode_b64url(&[PHONE_NOISE_HEX_BYTE; 32])
}

fn other_noise() -> String {
    encode_b64url(&[0x33; 32])
}

/// A host sender: a phone-style identity from its own noise key, pinned by nodeId and key.
fn sender_noise() -> String {
    encode_b64url(&[0x11; 32])
}

fn sender() -> PenIdentity {
    PenIdentity::from_phone_noise_key([0x11; 32]).expect("sender")
}

struct Fixture {
    owner: u64,
    handle: String,
    public_key: String,
}

impl Fixture {
    fn new() -> Self {
        let owner = pen_sleep_owner_open().expect("owner");
        let created = pen_sleep_create(owner, 64, 16384).expect("create");
        Self {
            owner,
            handle: created.handle_id,
            public_key: created.public_key,
        }
    }

    fn pinned() -> Self {
        let f = Self::new();
        let s = sender();
        pen_sleep_pin_sender(f.owner, f.handle.clone(), s.node_id(), s.sign_pub_b64())
            .expect("pin");
        f
    }

    fn seal(&self, text: &str) -> String {
        pen_sleep_seal_signed(
            self.public_key.clone(),
            sender_noise(),
            encode_b64url(text.as_bytes()),
        )
        .expect("seal")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = pen_sleep_owner_close(self.owner);
    }
}

fn payloads(json: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(json).expect("json");
    v["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| {
            let b64 = i
                .as_str()
                .unwrap_or_else(|| i["payload"].as_str().expect("payload"));
            String::from_utf8(decode_b64url(b64).expect("b64")).expect("utf8")
        })
        .collect()
}

fn is_refused(e: &PenSleepError, needle: &str) -> bool {
    matches!(e, PenSleepError::Refused { detail } if detail.contains(needle))
}

#[test]
fn a_handle_round_trips_through_the_exports() {
    let _s = serial();
    let f = Fixture::pinned();
    assert_eq!(pen_sleep_ffi_version(), 1);
    let env = f.seal("hello");
    assert_eq!(
        pen_sleep_open(f.owner, f.handle.clone(), env.clone()).expect("open"),
        encode_b64url(b"hello")
    );
    // A nodeId that is a valid id of another key never pins.
    let other = PenIdentity::from_phone_noise_key([0x44; 32]).expect("other");
    let err = pen_sleep_pin_sender(
        f.owner,
        f.handle.clone(),
        other.node_id(),
        sender().sign_pub_b64(),
    )
    .expect_err("mismatched pin");
    assert!(is_refused(&err, "nodeId"), "{err}");
    let state = pen_sleep_export_state(f.owner, f.handle.clone()).expect("export");
    let restored = pen_sleep_restore(f.owner, state, 64, 16384).expect("restore");
    assert_eq!(restored.public_key, f.public_key);
    assert!(pen_sleep_stop(f.owner, restored.handle_id.clone()).expect("stop"));
    assert_eq!(
        pen_sleep_open(f.owner, restored.handle_id, env),
        Err(PenSleepError::UnknownHandle)
    );
}

#[test]
fn go_state_and_a_go_v2_envelope_open_through_the_exports() {
    let _s = serial();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../goat2-mobile-transport/tests/fixtures/svc_l2cd/go_vectors.json"
    );
    let go: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("vectors")).expect("json");
    let sleep = &go["sleep"];
    let hex = |k: &str| -> Vec<u8> {
        let s = sleep[k].as_str().expect(k);
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    };
    let owner = pen_sleep_owner_open().expect("owner");
    let state = sleep["state"].as_str().expect("state");
    let restored =
        pen_sleep_restore(owner, encode_b64url(state.as_bytes()), 64, 16384).expect("restore");
    assert_eq!(restored.public_key, encode_b64url(&hex("recipientPub")));
    pen_sleep_pin_sender(
        owner,
        restored.handle_id.clone(),
        sleep["senderNodeId"].as_str().expect("node").to_owned(),
        encode_b64url(&hex("senderPub")),
    )
    .expect("pin Go sender");
    let opened =
        pen_sleep_open(owner, restored.handle_id, encode_b64url(&hex("envelopeV2"))).expect("open");
    assert_eq!(
        decode_b64url(&opened).expect("b64"),
        sleep["plaintextV2"].as_str().expect("pt").as_bytes()
    );
    pen_sleep_owner_close(owner).expect("close");
}

#[test]
fn a_drain_is_reserved_until_settled_and_a_stale_enqueue_is_withdrawn() {
    let _s = serial();
    let f = Fixture::pinned();
    pen_sleep_enqueue(f.owner, f.handle.clone(), f.seal("a")).expect("a");
    let stale = pen_sleep_enqueue(f.owner, f.handle.clone(), f.seal("b")).expect("b");
    assert!(pen_sleep_withdraw(f.owner, f.handle.clone(), stale).expect("withdraw"));
    let first = pen_sleep_drain(f.owner, f.handle.clone()).expect("drain");
    assert_eq!(payloads(&first.json), ["a"]);
    let v: Value = serde_json::from_str(&first.json).expect("json");
    assert_eq!(v["rejectedCount"], 0);
    assert_eq!(v["lastError"], "");
    assert!(
        pen_sleep_settle_drain(f.owner, f.handle.clone(), first.token, false).expect("rollback")
    );
    let again = pen_sleep_drain(f.owner, f.handle.clone()).expect("drain again");
    assert_eq!(payloads(&again.json), ["a"]);
    assert!(pen_sleep_settle_drain(f.owner, f.handle.clone(), again.token, true).expect("commit"));
    assert!(!pen_sleep_settle_drain(f.owner, f.handle.clone(), again.token, true).expect("twice"));
    assert_eq!(
        payloads(
            &pen_sleep_drain(f.owner, f.handle.clone())
                .expect("empty")
                .json
        ),
        Vec::<String>::new()
    );
}

#[test]
fn owners_isolate_handles_and_closing_one_stops_them_all() {
    let _s = serial();
    let a = pen_sleep_owner_open().expect("a");
    let b = pen_sleep_owner_open().expect("b");
    assert_ne!(a, b);
    let h = pen_sleep_create(a, 4, 1024).expect("create").handle_id;
    assert_eq!(
        pen_sleep_export_state(b, h.clone()),
        Err(PenSleepError::UnknownHandle)
    );
    assert!(!pen_sleep_stop(b, h.clone()).expect("foreign stop"));
    let hb = pen_sleep_create(b, 4, 1024).expect("create b").handle_id;
    assert_eq!(pen_sleep_owner_close(a).expect("close"), 1);
    assert!(matches!(
        pen_sleep_export_state(a, h),
        Err(PenSleepError::Stopped { .. })
    ));
    assert!(matches!(
        pen_sleep_create(a, 4, 1024),
        Err(PenSleepError::Stopped { .. })
    ));
    pen_sleep_export_state(b, hb).expect("other owner untouched");
    for _ in 1..MAX_SLEEP_HANDLES_PER_OWNER {
        pen_sleep_create(b, 1, 1).expect("within cap");
    }
    let err = pen_sleep_create(b, 1, 1).expect_err("over cap");
    assert!(is_refused(&err, "at most"), "{err}");
    assert_eq!(pen_sleep_owner_close(b).expect("close b"), 64);
    assert_eq!(pen_sleep_owner_close(b).expect("close twice"), 0);
}

// ---- fake relay -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Req {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

enum Reply {
    Respond(u16, Vec<u8>),
    /// Respond after the test sends on the paired channel.
    Hold(Receiver<()>, u16, Vec<u8>),
    /// Read the request and answer nothing until the client goes away.
    Silent,
}

struct Relay {
    base: String,
    requests: Arc<Mutex<Vec<Req>>>,
    seen: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Relay {
    fn start(script: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (seen_tx, seen) = mpsc::channel();
        let log = Arc::clone(&requests);
        let thread = thread::spawn(move || serve(listener, script, log, seen_tx));
        Self {
            base,
            requests,
            seen,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> Vec<Req> {
        self.requests.lock().expect("log").clone()
    }

    fn wait_seen(&self) {
        self.seen
            .recv_timeout(Duration::from_secs(10))
            .expect("relay saw the request");
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        // Unblock a listener still waiting for a connection the test never made.
        let _ = TcpStream::connect(self.base.trim_start_matches("http://"));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Req> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let target = first.next()?.to_owned();
    let headers: BTreeMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Req {
        method,
        target,
        headers,
        body,
    })
}

fn respond(stream: &mut TcpStream, status: u16, body: &[u8]) {
    let extra = if (300..400).contains(&status) {
        "Location: https://elsewhere.test/\r\n"
    } else {
        ""
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\n{extra}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn serve(listener: TcpListener, script: Vec<Reply>, log: Arc<Mutex<Vec<Req>>>, seen: Sender<()>) {
    // Each connection gets its own thread, so a silent or held answer never stalls the next connection.
    let mut handlers = Vec::new();
    for reply in script {
        let Ok((stream, _)) = listener.accept() else {
            break;
        };
        let (log, seen) = (Arc::clone(&log), seen.clone());
        handlers.push(thread::spawn(move || handle(stream, reply, &log, &seen)));
    }
    for h in handlers {
        let _ = h.join();
    }
}

fn handle(mut stream: TcpStream, reply: Reply, log: &Mutex<Vec<Req>>, seen: &Sender<()>) {
    let Some(req) = read_request(&mut stream) else {
        return;
    };
    log.lock().expect("log").push(req);
    let _ = seen.send(());
    match reply {
        Reply::Respond(status, body) => respond(&mut stream, status, &body),
        Reply::Hold(rx, status, body) => {
            let _ = rx.recv_timeout(Duration::from_secs(20));
            respond(&mut stream, status, &body);
        }
        Reply::Silent => {
            let mut sink = [0u8; 64];
            let deadline = Instant::now() + Duration::from_secs(20);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
            while Instant::now() < deadline {
                match stream.read(&mut sink) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => break,
                }
            }
        }
    }
}

/// Go's canonical message: "pen-sleep-ingress/1 <op>" then NUL-separated fields.
fn go_message(op: &str, fields: &[&str]) -> Vec<u8> {
    let mut out = format!("pen-sleep-ingress/1 {op}").into_bytes();
    for f in fields {
        out.push(0);
        out.extend_from_slice(f.as_bytes());
    }
    out
}

fn go_signer() -> [u8; 32] {
    decode_b64url(GO_PHONE_SIGN_PUB)
        .expect("vector")
        .try_into()
        .expect("32 bytes")
}

/// Checks Go's headers and the signature over `fields` (the timestamp is appended from the header).
fn assert_signed(req: &Req, op: &str, fields: &[&str]) {
    assert_eq!(req.headers["x-pen-account-id"], ACCOUNT);
    assert_eq!(
        req.headers["x-pen-sign-pub"], GO_PHONE_SIGN_PUB,
        "Go's phone signer"
    );
    let ts = req.headers["x-pen-timestamp"].clone();
    let mut all = fields.to_vec();
    all.push(&ts);
    let sig = decode_b64url(&req.headers["x-pen-signature"]).expect("sig");
    verify_ed25519(&go_signer(), &go_message(op, &all), &sig).expect("signature under Go's signer");
}

fn pull_body(envs: &[(&str, &str)]) -> Vec<u8> {
    let items: Vec<Value> = envs
        .iter()
        .map(|(id, env)| serde_json::json!({ "id": id, "envelope": env }))
        .collect();
    serde_json::to_vec(
        &serde_json::json!({ "envelopes": items, "nextCursor": "c2", "hasMore": true }),
    )
    .expect("body")
}

fn pull(
    f: &Fixture,
    relay: &Relay,
    cursor: &str,
    limit: u32,
    auto_ack: bool,
) -> Result<PenSleepPull, PenSleepError> {
    pen_sleep_pull_json(
        f.owner,
        f.handle.clone(),
        phone_noise(),
        relay.base.clone(),
        ACCOUNT.into(),
        DEVICE.into(),
        cursor.into(),
        limit,
        auto_ack,
        5_000,
    )
}

fn ack(
    f: &Fixture,
    base: &str,
    noise: &str,
    account: &str,
    device: &str,
    csv: &str,
    timeout_ms: u32,
) -> Result<u32, PenSleepError> {
    pen_sleep_ack(
        f.owner,
        f.handle.clone(),
        noise.into(),
        base.into(),
        account.into(),
        device.into(),
        csv.into(),
        timeout_ms,
    )
}

fn digests(pull: &PenSleepPull) -> String {
    let v: Value = serde_json::from_str(&pull.json).expect("json");
    v["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| i["envelopeDigest"].as_str().expect("digest").to_owned())
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn a_pull_without_a_pinned_sender_sends_nothing() {
    let _s = serial();
    let f = Fixture::new();
    let relay = Relay::start(vec![Reply::Respond(200, pull_body(&[]))]);
    let err = pull(&f, &relay, "", 8, false).expect_err("no pin");
    assert!(is_refused(&err, "no trusted sender"), "{err}");
    drop(f);
    assert!(relay.requests().is_empty());
}

/// A runtime inside a runtime panics, and the phone turns sleep ingress off for good after an internal fault.
#[test]
fn a_relay_call_from_inside_an_async_runtime_is_refused_and_the_next_one_works() {
    let _s = serial();
    let f = Fixture::pinned();
    let envelope = f.seal("one");
    let relay = Relay::start(vec![Reply::Respond(200, pull_body(&[("e1", &envelope)]))]);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    // More calls than an owner may have waiting: a refused one gives its place back.
    for _ in 0..=MAX_SLEEP_RELAY_CALLS_PER_OWNER {
        let errors = runtime.block_on(async {
            [
                pull(&f, &relay, "", 8, false).map(drop),
                ack(&f, &relay.base, &phone_noise(), ACCOUNT, DEVICE, "", 5_000).map(drop),
                pen_sleep_post_json(
                    f.owner,
                    phone_noise(),
                    relay.base.clone(),
                    ACCOUNT.into(),
                    DEVICE.into(),
                    envelope.clone(),
                    5_000,
                )
                .map(drop),
            ]
        });
        for error in errors {
            let error = error.expect_err("inside a runtime");
            assert!(is_refused(&error, "async runtime"), "{error:?}");
        }
    }
    assert!(relay.requests().is_empty());
    let got = pull(&f, &relay, "", 8, false).expect("pull");
    assert_eq!(payloads(&got.json), ["one"]);
}

#[test]
fn pull_and_ack_are_signed_like_go_and_consume_the_leases() {
    let _s = serial();
    let f = Fixture::pinned();
    let (e1, e2) = (f.seal("one"), f.seal("two"));
    let relay = Relay::start(vec![
        Reply::Respond(200, pull_body(&[("e1", &e1), ("e2", &e2)])),
        Reply::Respond(204, Vec::new()),
    ]);
    let got = pull(&f, &relay, "c1", 2, false).expect("pull");
    let v: Value = serde_json::from_str(&got.json).expect("json");
    assert_eq!(payloads(&got.json), ["one", "two"]);
    assert_eq!(v["items"][0]["id"], "e1");
    assert_eq!(v["items"][0]["senderPub"], sender().sign_pub_b64());
    assert_eq!(
        v["items"][0]["envelopeDigest"],
        encode_b64url(&Sha256::digest(decode_b64url(&e1).expect("e1")))
    );
    assert_eq!(
        (v["nextCursor"].as_str(), v["hasMore"].as_bool()),
        (Some("c2"), Some(true))
    );
    let csv = digests(&got);
    assert_eq!(
        ack(
            &f,
            &relay.base,
            &phone_noise(),
            ACCOUNT,
            DEVICE,
            &csv,
            5_000
        )
        .expect("ack"),
        2
    );
    // Consumed digests need no second request.
    assert_eq!(
        ack(
            &f,
            &relay.base,
            &phone_noise(),
            ACCOUNT,
            DEVICE,
            &csv,
            5_000
        )
        .expect("again"),
        0
    );
    let reqs = relay.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        (reqs[0].method.as_str(), reqs[0].target.as_str()),
        ("GET", "/v1/sleep-ingress/dev-1?cursor=c1&limit=2")
    );
    assert_signed(&reqs[0], "pull", &[DEVICE, ACCOUNT, "c1", "2"]);
    assert_eq!(
        (reqs[1].method.as_str(), reqs[1].target.as_str()),
        ("POST", "/v1/sleep-ingress/dev-1/ack")
    );
    assert_signed(&reqs[1], "ack", &[DEVICE, ACCOUNT, "e1,e2"]);
    let body: Value = serde_json::from_slice(&reqs[1].body).expect("ack body");
    assert_eq!(body["ackIds"], serde_json::json!(["e1", "e2"]));
    assert_eq!(
        (body["accountId"].as_str(), body["deviceId"].as_str()),
        (Some(ACCOUNT), Some(DEVICE))
    );
    assert_eq!(body["signPub"], GO_PHONE_SIGN_PUB);
    assert_eq!(
        body["proof"].as_str(),
        Some(reqs[1].headers["x-pen-signature"].as_str())
    );
    assert_eq!(body["ts"].to_string(), reqs[1].headers["x-pen-timestamp"]);
}

#[test]
fn a_failed_ack_rolls_back_and_the_relay_error_text_is_status_only() {
    let _s = serial();
    let f = Fixture::pinned();
    let e1 = f.seal("one");
    let relay = Relay::start(vec![
        Reply::Respond(200, pull_body(&[("e1", &e1)])),
        Reply::Respond(500, b"echo proof=SECRET-ECHO".to_vec()),
        Reply::Respond(200, pull_body(&[("e1", &e1)])),
        Reply::Silent,
        Reply::Respond(200, pull_body(&[("e1", &e1)])),
    ]);
    let first = pull(&f, &relay, "", 8, false).expect("pull");
    let err = ack(
        &f,
        &relay.base,
        &phone_noise(),
        ACCOUNT,
        DEVICE,
        &digests(&first),
        5_000,
    )
    .expect_err("500");
    let text = err.to_string();
    assert!(
        text.contains("500") && !text.contains("SECRET-ECHO"),
        "{text}"
    );
    // Rolled back: redelivered at once.
    let second = pull(&f, &relay, "", 8, false).expect("redelivered");
    assert_eq!(payloads(&second.json), ["one"]);
    // A request that times out rolls back too.
    let err = ack(
        &f,
        &relay.base,
        &phone_noise(),
        ACCOUNT,
        DEVICE,
        &digests(&second),
        300,
    )
    .expect_err("timeout");
    assert!(is_refused(&err, "timed out"), "{err}");
    let third = pull(&f, &relay, "", 8, false).expect("redelivered after timeout");
    assert_eq!(payloads(&third.json), ["one"]);
}

#[test]
fn an_ack_of_another_identity_base_account_or_device_sends_nothing() {
    let _s = serial();
    let f = Fixture::pinned();
    let e1 = f.seal("one");
    let relay = Relay::start(vec![Reply::Respond(200, pull_body(&[("e1", &e1)]))]);
    let got = pull(&f, &relay, "", 8, false).expect("pull");
    let csv = digests(&got);
    let port = relay.base.rsplit(':').next().expect("port").to_owned();
    let other_base = format!("http://localhost:{port}");
    for (base, noise, account, device) in [
        (relay.base.as_str(), other_noise(), ACCOUNT, DEVICE),
        (other_base.as_str(), phone_noise(), ACCOUNT, DEVICE),
        (relay.base.as_str(), phone_noise(), "acct_other", DEVICE),
        (relay.base.as_str(), phone_noise(), ACCOUNT, "dev-2"),
    ] {
        let err = ack(&f, base, &noise, account, device, &csv, 5_000).expect_err("foreign binding");
        assert!(is_refused(&err, "another queue or identity"), "{err}");
    }
    assert_eq!(relay.requests().len(), 1, "only the pull reached the relay");
}

#[test]
fn a_second_ack_while_one_is_in_flight_is_refused() {
    let _s = serial();
    let f = Arc::new(Fixture::pinned());
    let e1 = f.seal("one");
    let (release, hold) = mpsc::channel();
    let relay = Relay::start(vec![
        Reply::Respond(200, pull_body(&[("e1", &e1)])),
        Reply::Hold(hold, 200, Vec::new()),
    ]);
    let got = pull(&f, &relay, "", 8, false).expect("pull");
    relay.wait_seen();
    let csv = digests(&got);
    let (f2, base, csv2) = (Arc::clone(&f), relay.base.clone(), csv.clone());
    let first =
        thread::spawn(move || ack(&f2, &base, &phone_noise(), ACCOUNT, DEVICE, &csv2, 10_000));
    relay.wait_seen();
    let err = ack(
        &f,
        &relay.base,
        &phone_noise(),
        ACCOUNT,
        DEVICE,
        &csv,
        5_000,
    )
    .expect_err("in flight");
    assert!(is_refused(&err, "already in flight"), "{err}");
    release.send(()).expect("release");
    assert_eq!(first.join().expect("join").expect("first ack"), 1);
}

#[test]
fn stopping_a_handle_aborts_its_blocked_pull_and_closing_the_owner_aborts_a_post() {
    let _s = serial();
    let f = Arc::new(Fixture::pinned());
    let relay = Relay::start(vec![Reply::Silent, Reply::Silent]);
    let (f2, base) = (Arc::clone(&f), relay.base.clone());
    let started = Instant::now();
    let blocked = thread::spawn(move || {
        pen_sleep_pull_json(
            f2.owner,
            f2.handle.clone(),
            phone_noise(),
            base,
            ACCOUNT.into(),
            DEVICE.into(),
            String::new(),
            8,
            false,
            60_000,
        )
    });
    relay.wait_seen();
    assert!(pen_sleep_stop(f.owner, f.handle.clone()).expect("stop"));
    let res = blocked.join().expect("join");
    assert!(matches!(res, Err(PenSleepError::Stopped { .. })), "{res:?}");
    assert!(started.elapsed() < Duration::from_secs(10));

    let owner = f.owner;
    let (base, env) = (relay.base.clone(), f.seal("post"));
    let started = Instant::now();
    let posting = thread::spawn(move || {
        pen_sleep_post_json(
            owner,
            phone_noise(),
            base,
            ACCOUNT.into(),
            DEVICE.into(),
            env,
            60_000,
        )
    });
    relay.wait_seen();
    pen_sleep_owner_close(owner).expect("close");
    let res = posting.join().expect("join");
    assert!(matches!(res, Err(PenSleepError::Stopped { .. })), "{res:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn an_owner_has_at_most_four_relay_calls_waiting() {
    let _s = serial();
    let f = Arc::new(Fixture::pinned());
    let relay = Relay::start(
        (0..MAX_SLEEP_RELAY_CALLS_PER_OWNER)
            .map(|_| Reply::Silent)
            .collect(),
    );
    let blocked: Vec<_> = (0..MAX_SLEEP_RELAY_CALLS_PER_OWNER)
        .map(|_| {
            let (f2, base) = (Arc::clone(&f), relay.base.clone());
            let t = thread::spawn(move || {
                pen_sleep_pull_json(
                    f2.owner,
                    f2.handle.clone(),
                    phone_noise(),
                    base,
                    ACCOUNT.into(),
                    DEVICE.into(),
                    String::new(),
                    8,
                    false,
                    60_000,
                )
            });
            relay.wait_seen();
            t
        })
        .collect();
    let err = pull(&f, &relay, "", 8, false).expect_err("fifth call");
    assert!(is_refused(&err, "relay calls in flight"), "{err}");
    assert!(pen_sleep_stop(f.owner, f.handle.clone()).expect("stop"));
    for t in blocked {
        assert!(matches!(
            t.join().expect("join"),
            Err(PenSleepError::Stopped { .. })
        ));
    }
    // The slots came back: the owner may call the relay again (refused here only for the stopped handle).
    let other = pen_sleep_create(f.owner, 4, 1024)
        .expect("create")
        .handle_id;
    let err = pen_sleep_pull_json(
        f.owner,
        other,
        phone_noise(),
        relay.base.clone(),
        ACCOUNT.into(),
        DEVICE.into(),
        String::new(),
        8,
        false,
        1_000,
    )
    .expect_err("no pin");
    assert!(is_refused(&err, "no trusted sender"), "{err}");
}

#[test]
fn auto_ack_acknowledges_in_the_same_call_and_a_stale_pull_releases_only_its_delivery() {
    let _s = serial();
    let f = Fixture::pinned();
    let (e1, e2) = (f.seal("one"), f.seal("two"));
    let relay = Relay::start(vec![
        Reply::Respond(200, pull_body(&[("e1", &e1)])),
        Reply::Respond(200, Vec::new()),
        Reply::Respond(200, pull_body(&[("e2", &e2)])),
        Reply::Respond(200, pull_body(&[("e2", &e2)])),
    ]);
    let auto = pull(&f, &relay, "", 8, true).expect("auto-ack pull");
    let v: Value = serde_json::from_str(&auto.json).expect("json");
    assert_eq!(
        (v["ackedCount"].as_u64(), v["ackError"].as_str()),
        (Some(1), Some(""))
    );
    assert_eq!(relay.requests()[1].target, "/v1/sleep-ingress/dev-1/ack");
    let stale = pull(&f, &relay, "", 8, false).expect("pull");
    assert_eq!(
        pen_sleep_release_delivery(f.owner, f.handle.clone(), stale.delivery).expect("release"),
        1
    );
    assert_eq!(
        payloads(&pull(&f, &relay, "", 8, false).expect("redelivered").json),
        ["two"]
    );
}

#[test]
fn redirects_and_oversized_answers_are_refused() {
    let _s = serial();
    let f = Fixture::pinned();
    let relay = Relay::start(vec![
        Reply::Respond(302, Vec::new()),
        Reply::Respond(200, vec![b' '; (4 << 20) + 1]),
    ]);
    let err = pull(&f, &relay, "", 8, false).expect_err("302");
    assert!(is_refused(&err, "redirect"), "{err}");
    let err = pull(&f, &relay, "", 8, false).expect_err("oversized");
    assert!(is_refused(&err, "exceeds"), "{err}");
}

#[test]
fn post_is_signed_over_the_envelope_digest_and_accepts_go_answers() {
    let _s = serial();
    let f = Fixture::pinned();
    let env = f.seal("posted");
    let relay = Relay::start(vec![
        Reply::Respond(201, br#"{"id":"env-9","queuedAtMs":42}"#.to_vec()),
        Reply::Respond(204, Vec::new()),
        Reply::Respond(200, Vec::new()),
        Reply::Respond(200, b"{}".to_vec()),
        Reply::Respond(500, b"proof=SECRET-ECHO".to_vec()),
    ]);
    let post = || {
        pen_sleep_post_json(
            f.owner,
            phone_noise(),
            relay.base.clone(),
            ACCOUNT.into(),
            DEVICE.into(),
            env.clone(),
            5_000,
        )
    };
    let first: Value = serde_json::from_str(&post().expect("201")).expect("json");
    assert_eq!(
        (
            first["envelopeId"].as_str(),
            first["statusCode"].as_u64(),
            first["queuedAtMs"].as_i64()
        ),
        (Some("env-9"), Some(201), Some(42))
    );
    for status in [204, 200, 200] {
        let v: Value = serde_json::from_str(&post().expect("empty answer")).expect("json");
        assert_eq!(
            (v["envelopeId"].as_str(), v["statusCode"].as_u64()),
            (Some(""), Some(status))
        );
        assert!(
            v["queuedAtMs"].as_i64().expect("ts") > 1_700_000_000_000,
            "signing time"
        );
    }
    let err = post().expect_err("500").to_string();
    assert!(err.contains("500") && !err.contains("SECRET-ECHO"), "{err}");
    let reqs = relay.requests();
    assert_eq!(
        (reqs[0].method.as_str(), reqs[0].target.as_str()),
        ("POST", "/v1/sleep-ingress/dev-1")
    );
    let digest = encode_b64url(&Sha256::digest(decode_b64url(&env).expect("env")));
    assert_signed(&reqs[0], "post", &[DEVICE, ACCOUNT, &digest]);
    let body: Value = serde_json::from_slice(&reqs[0].body).expect("body");
    assert_eq!(body["envelope"].as_str(), Some(env.as_str()));
}

#[test]
fn the_bindings_carry_the_sleep_exports_and_stay_synchronous() {
    let _s = serial();
    let exe = std::env::current_exe().expect("exe");
    let deps = exe.parent().expect("deps");
    let name = if cfg!(target_os = "macos") {
        "libgoat2_client_ffi.dylib"
    } else if cfg!(windows) {
        "goat2_client_ffi.dll"
    } else {
        "libgoat2_client_ffi.so"
    };
    let source = camino::Utf8PathBuf::from_path_buf(deps.join(name)).expect("utf8");
    let dir = tempfile::tempdir().expect("tmp");
    let out = camino::Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("utf8");
    uniffi::generate(uniffi::GenerateOptions {
        languages: vec![
            uniffi::TargetLanguage::Swift,
            uniffi::TargetLanguage::Kotlin,
        ],
        source,
        out_dir: out.clone(),
        format: false,
        crate_filter: Some("goat2_client_ffi".to_owned()),
        metadata_no_deps: true,
        features: Vec::new(),
        all_features: false,
        no_default_features: false,
        target: None,
        config_override: None,
    })
    .expect("generate");
    let swift = std::fs::read_to_string(out.join("GoatClientCore.swift")).expect("swift");
    let kotlin =
        std::fs::read_to_string(out.join("expo/modules/goatpenrs/core/goat_client_core.kt"))
            .expect("kotlin");
    for symbol in [
        "public func penSleepFfiVersion() -> UInt32",
        "public func penSleepOwnerOpen()throws  -> UInt64",
        "public func penSleepCreate(owner: UInt64, maxDepth: UInt32, maxPayload: UInt32)throws  -> PenSleepCreated",
        "public func penSleepPullJson(",
        "public func penSleepDrain(owner: UInt64, handleId: String)throws  -> PenSleepDrain",
        "enum PenSleepError: Swift.Error",
    ] {
        assert!(swift.contains(symbol), "Swift bindings lack {symbol:?}");
    }
    for symbol in [
        "fun `penSleepFfiVersion`(): kotlin.UInt",
        "fun `penSleepOwnerClose`(`owner`: kotlin.ULong): kotlin.UInt",
        "fun `penSleepSettleDrain`(",
        "sealed class PenSleepException",
    ] {
        assert!(kotlin.contains(symbol), "Kotlin bindings lack {symbol:?}");
    }
    // Kotlin's Exception already has a message: an error field of that name generates `val message` next to
    // `override val message`, which does not compile (no kotlinc here, so the generated text is checked).
    let start = kotlin
        .find("sealed class PenSleepException")
        .expect("error class");
    let end = kotlin[start..]
        .find("companion object ErrorHandler")
        .map_or(kotlin.len(), |i| start + i);
    let errors = &kotlin[start..end];
    assert!(
        !errors.contains("val `message`"),
        "PenSleepException declares a message field:\n{errors}"
    );
    assert!(errors.contains("val `detail`: kotlin.String"));
    assert!(!swift.contains(" async "));
    assert!(!kotlin.contains("suspend fun"));
}
