//! The pairing group's FFI (`pen_pairing_ffi`, L2-A-wire) driven the way Swift and Kotlin drive it: every export from
//! a plain thread, never inside a runtime.
//!
//! - against a real `goat2-pen` relay and daemon with the L2-A goat2 program (`svc_l2a_support`): a service invite
//!   pairing (202, 204, 200) whose code matches the daemon's, the Checking probe and the identity read before and after
//!   the phone is listed, the room key;
//! - against loopback fakes: device login, Apple (one opaque failure), push register / unregister, account room events
//!   and stop, shutdown during a held call, input refusals that never echo the input.
//!
//! Every child is isolated and reaped (pen_go_support); every fake proves it accepted before a deadline is armed.

#![cfg(unix)]

#[path = "pen_go_support/mod.rs"]
mod pen_go_support;
#[path = "../../goat2-mobile-transport/tests/svc_l2a_support/mod.rs"]
mod svc_l2a_support;

use goat2_client_ffi::pen_pairing_ffi::{
    PenAccountRoomEvents, PenPairingConfig, PenPairingService, PenServiceDial, PenServiceError,
    codes, pen_pairing_identity_from_noise_key, pen_pairing_new_identity,
};
use goat2_client_ffi::{PenChannel, PenPqMode};
use goat2_mobile_transport::pen::identity::{PenIdentity, encode_b64url};
use pen_go_support::{Node, NodeOptions, Relay, Root};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use svc_l2a_support::{PairMode, Program, ROOM_KEY_B64};

fn service() -> Arc<PenPairingService> {
    PenPairingService::new(PenPairingConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        // Loopback relays are not on the compiled allowlist.
        enforce_relay_allowlist: false,
        allow_loopback: true,
    })
}

fn dial(node: &Node, relay: &str, noise_key: &str) -> PenServiceDial {
    PenServiceDial {
        node_id: node.node_id.clone(),
        remote_noise_pub_b64: node.noise_pub_b64.clone(),
        local_noise_key_b64: noise_key.to_owned(),
        relays: vec![relay.to_owned()],
        direct: vec![],
        service: String::new(),
        timeout_ms: 15_000,
    }
}

fn code(r: Result<impl std::fmt::Debug, PenServiceError>) -> String {
    r.expect_err("an error").code().to_owned()
}

// ---- Real relay and daemon ----

#[test]
fn a_phone_pairs_through_the_ffi_and_the_probe_and_identity_read_follow_its_listing() {
    let root = Root::new();
    let relay = Relay::start(&root);
    let node = Node::start(
        &root,
        "a",
        &NodeOptions {
            relays: vec![relay.url()],
            ..Default::default()
        },
    );
    node.wait_uplinks(&[relay.url()]);
    let program = Program::start(PairMode::Approve);
    program.register(&node);
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).unwrap();
    program.with_ctl(|c| c.invite(&node, &secret));

    let svc = service();
    let phone = pen_pairing_new_identity().unwrap();
    let key = phone
        .noise_key_b64
        .clone()
        .expect("a new identity carries its key");
    let d = dial(&node, &relay.url(), &key);

    // Not listed yet: the probe is not issued and the identity read is refused by the node.
    assert!(!svc.pair_probe(d.clone(), "/ws".into()).unwrap());
    let refused = svc
        .pair_read_first_frame(d.clone(), "/ws".into(), 15_000)
        .unwrap_err();
    assert_eq!(refused.code(), codes::REFUSED, "{refused:?}");
    assert!(
        refused.message().starts_with("ERR_PEN_REFUSED: "),
        "{refused:?}"
    );

    let opened = svc
        .pair_open(d.clone(), encode_b64url(&secret))
        .expect("pairing stream");
    assert_eq!(opened.code.len(), 6);
    assert!(opened.code.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(opened.handshake_hash_b64.len(), 43);

    let body = r#"{"name":"Test Phone","platform":"ios","appVersion":"9.9.9"}"#;
    let post = svc
        .pair_request(
            opened.pairing_id.clone(),
            "POST".into(),
            "/api/pen/pair".into(),
            body.into(),
            35_000,
        )
        .unwrap();
    assert_eq!(post.status, 202);
    // The program saw the delivery (its SAS) before it answered the 202.
    assert_eq!(
        *program.pairing_sas.lock().unwrap(),
        vec![opened.sas_b64.clone()],
        "both ends derive one SAS"
    );
    assert_eq!(
        program.pair_bodies.lock().unwrap()[0],
        serde_json::from_str::<serde_json::Value>(body).unwrap()
    );
    let first = svc
        .pair_request(
            opened.pairing_id.clone(),
            "GET".into(),
            "/api/pen/pair/result".into(),
            String::new(),
            35_000,
        )
        .unwrap();
    assert_eq!(first.status, 204);
    let paired = svc
        .pair_request(
            opened.pairing_id.clone(),
            "GET".into(),
            "/api/pen/pair/result".into(),
            String::new(),
            35_000,
        )
        .unwrap();
    assert_eq!(paired.status, 200);
    let identity: serde_json::Value = serde_json::from_str(&paired.body).unwrap();
    assert_eq!(identity["deviceId"], "dev-1");
    assert_eq!(
        code(svc.pair_request(
            opened.pairing_id.clone(),
            "PUT".into(),
            "/x".into(),
            String::new(),
            1_000
        )),
        codes::INVALID_ARGUMENT
    );
    svc.pair_close(opened.pairing_id.clone());
    svc.pair_close(opened.pairing_id.clone());
    assert_eq!(
        code(svc.pair_request(
            opened.pairing_id,
            "GET".into(),
            "/api/pen/pair/result".into(),
            String::new(),
            1_000
        )),
        codes::PAIR_REQUEST
    );

    // Listed now: the probe is issued, the identity read returns the host's first frame, the room key arrives framed.
    assert!(svc.pair_probe(d.clone(), "/ws".into()).unwrap());
    let hello = r#"{"type":"phone_hello","v":1}"#;
    *program.first_frame.lock().unwrap() = Some(hello.to_owned());
    assert_eq!(
        svc.pair_read_first_frame(d.clone(), "/ws".into(), 15_000)
            .unwrap(),
        hello
    );
    let rk: serde_json::Value =
        serde_json::from_str(&svc.fetch_account_room_key(d).unwrap()).unwrap();
    assert_eq!(rk["status"], 200);
    assert_eq!(rk["accountId"], "1001");
    assert_eq!(rk["roomKey"], ROOM_KEY_B64);
    assert!(
        rk.get("relayUrl").is_none(),
        "empty strings are omitted like Go's bridge: {rk}"
    );
    svc.shutdown();
}

// ---- Loopback HTTP fakes ----

/// A loopback HTTP/1.1 server answering each connection's request with the next queued answer (status, body); an
/// answer of status 0 holds the connection without answering. Each accepted request is reported (head, body).
struct Fake {
    url: String,
    seen: mpsc::Receiver<(String, String)>,
    /// Dropping the fake ends its thread and closes the connections it holds.
    _stop: mpsc::Sender<()>,
}

fn fake(answers: Vec<(u16, &'static str)>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, seen) = mpsc::channel();
    let (stop, stopped) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for (status, body) in answers {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut r = BufReader::new(stream);
            let mut head = String::new();
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                head.push_str(&line);
            }
            let mut req = vec![0u8; len];
            let _ = r.read_exact(&mut req);
            let _ = tx.send((head, String::from_utf8_lossy(&req).into_owned()));
            let mut stream = r.into_inner();
            if status == 0 {
                held.push(stream);
                continue;
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
        // Held connections stay open until the test drops the fake.
        let _ = stopped.recv();
        drop(held);
    });
    Fake {
        url,
        seen,
        _stop: stop,
    }
}

const PHONE_KEY: [u8; 32] = [0x7a; 32];

#[test]
fn device_login_answers_cross_as_the_go_bridge_json_and_apple_failures_stay_opaque() {
    let svc = service();
    let key = encode_b64url(&PHONE_KEY);
    let f = fake(vec![
        (
            200,
            r#"{"deviceCode":"DEVCODE-SENTINEL","userCode":"ABCD-EFGH","verificationUri":"https://login.example/device","provider":"github","interval":1,"expiresIn":0}"#,
        ),
        (429, "{}"),
        (428, "{}"),
        (500, r#"{"error":"SENTINEL-apple"}"#),
    ]);
    let started: serde_json::Value = serde_json::from_str(
        &svc.start_device_login(
            key.clone(),
            f.url.clone(),
            "github".into(),
            "Jun's iPhone".into(),
            15_000,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        started,
        serde_json::json!({"provider":"github","deviceCode":"DEVCODE-SENTINEL","userCode":"ABCD-EFGH",
            "verificationUri":"https://login.example/device","expiresInSec":600,"intervalSec":5})
    );
    let (head, body) = f.seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(head.starts_with("POST /v1/device/start HTTP/1.1"), "{head}");
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sent["name"], "juns-iphone");
    assert_eq!(
        sent["noisePub"],
        PenIdentity::from_phone_noise_key(PHONE_KEY)
            .unwrap()
            .noise_pub_b64()
    );

    let limited = svc
        .start_device_login(
            key.clone(),
            f.url.clone(),
            "google".into(),
            "x".into(),
            15_000,
        )
        .unwrap_err();
    assert_eq!(limited.code(), codes::ACCOUNT_LOGIN);
    assert_eq!(
        limited.message(),
        "login: too many requests; try again shortly"
    );
    assert_eq!(
        svc.poll_device_token(
            key.clone(),
            f.url.clone(),
            "DEVCODE-SENTINEL".into(),
            15_000
        )
        .unwrap(),
        r#"{"pending":true}"#
    );
    for e in [
        svc.sign_in_with_apple(
            key.clone(),
            f.url.clone(),
            "x".into(),
            "TOKEN-SENTINEL".into(),
            "".into(),
            "nonce".into(),
            15_000,
        ),
        svc.sign_in_with_apple(
            key.clone(),
            f.url.clone(),
            "x".into(),
            "TOKEN-SENTINEL".into(),
            "".into(),
            "".into(),
            15_000,
        ),
        svc.sign_in_with_apple(
            "not-a-key".into(),
            f.url.clone(),
            "x".into(),
            "t".into(),
            "".into(),
            "n".into(),
            15_000,
        ),
        svc.sign_in_with_apple(
            key.clone(),
            "ftp://x".into(),
            "x".into(),
            "t".into(),
            "".into(),
            "n".into(),
            15_000,
        ),
    ] {
        let e = e.unwrap_err();
        assert_eq!(
            (e.code(), e.message()),
            (
                codes::APPLE_SIGN_IN,
                "Apple sign-in could not be completed."
            )
        );
    }
    // Timeouts outside 1..=120000 ms are refused before any request.
    assert_eq!(
        code(svc.start_device_login(key.clone(), f.url.clone(), "google".into(), "x".into(), 0)),
        codes::INVALID_ARGUMENT
    );
    assert_eq!(
        code(svc.poll_device_token(key, f.url, "c".into(), 120_001)),
        codes::INVALID_ARGUMENT
    );
}

#[test]
fn push_registration_returns_the_record_and_a_refusal_carries_only_its_status() {
    let svc = service();
    let key = encode_b64url(&PHONE_KEY);
    let f = fake(vec![
        (201, r#"{"registered":true,"registeredAtMs":77}"#),
        (403, r#"{"error":"TOKEN-SENTINEL"}"#),
        (404, "{}"),
    ]);
    let reg = svc
        .register_push_device(
            key.clone(),
            f.url.clone(),
            "acct_1".into(),
            "dev-1".into(),
            "ios".into(),
            "abcdef0123".into(),
            "production".into(),
            String::new(),
            15_000,
        )
        .unwrap();
    assert_eq!(
        (
            reg.device_id.as_str(),
            reg.status_code,
            reg.registered,
            reg.registered_at_ms
        ),
        ("dev-1", 201, true, 77)
    );
    let (head, _) = f.seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        head.starts_with("PUT /v1/push/devices/dev-1 HTTP/1.1"),
        "{head}"
    );
    let refused = svc
        .register_push_device(
            key.clone(),
            f.url.clone(),
            "acct_1".into(),
            "dev-1".into(),
            "ios".into(),
            "TOKEN-SENTINEL".into(),
            "production".into(),
            String::new(),
            15_000,
        )
        .unwrap_err();
    assert_eq!(
        (refused.code(), refused.message()),
        (codes::PUSH, "push: register answered 403")
    );
    svc.unregister_push_device(
        key,
        f.url,
        "acct_1".into(),
        "dev-1".into(),
        String::new(),
        15_000,
    )
    .unwrap();
}

// ---- Rooms, shutdown and refusals ----

#[derive(Default)]
struct Sink {
    events: Mutex<Vec<(String, String, String)>>,
    panic_first: std::sync::atomic::AtomicBool,
}

impl Sink {
    fn record(&self, room: String, kind: &str, value: String) {
        self.events
            .lock()
            .unwrap()
            .push((room, kind.to_owned(), value));
        if self
            .panic_first
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            panic!("the sink fails once");
        }
    }
    fn count(&self) -> usize {
        self.events.lock().unwrap().len()
    }
}

impl PenAccountRoomEvents for Sink {
    fn on_presence(&self, room_id: String, snapshot_json: String) {
        self.record(room_id, "presence", snapshot_json);
    }
    fn on_state(&self, room_id: String, state: String) {
        self.record(room_id, "state", state);
    }
    fn on_error(&self, room_id: String, message: String) {
        self.record(room_id, "error", message);
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok() {
        // discipline-allow: test-wall-clock the readiness bound of a poll; no deadline under test is armed here
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        // discipline-allow: test-fixed-sleep the 20 ms step of a poll bounded by the 10 s deadline above
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn room_events_carry_their_room_id_survive_a_failing_sink_and_end_at_stop() {
    let svc = service();
    // A relay that refuses connections: the room keeps reconnecting and reports it.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let sink = Arc::new(Sink::default());
    sink.panic_first
        .store(true, std::sync::atomic::Ordering::Release);
    let room = svc
        .subscribe_account_room(
            encode_b64url(&PHONE_KEY),
            "acct_vec-1".into(),
            ROOM_KEY_B64.into(),
            relay,
            String::new(),
            sink.clone(),
        )
        .unwrap();
    wait_for("two events after the failing first one", || {
        sink.count() >= 2
    });
    for (id, kind, value) in sink.events.lock().unwrap().iter() {
        assert_eq!(id, &room);
        if kind == "error" {
            assert!(value.starts_with("account room: "), "{value}");
        }
    }
    svc.update_account_room_network_state(room.clone(), "offline".into())
        .unwrap();
    assert_eq!(
        code(svc.update_account_room_network_state(room.clone(), "moon".into())),
        codes::INVALID_ARGUMENT
    );
    svc.stop_account_room(room.clone());
    let after = sink.count();
    // The room's callback task ends right after its final "stopped", which may come before stop returns or after it.
    let is_stopped =
        |(_, kind, value): &(String, String, String)| kind == "state" && value == "stopped";
    wait_for("the final stopped", || {
        sink.events.lock().unwrap().iter().any(is_stopped)
    });
    let events = sink.events.lock().unwrap().clone();
    assert_eq!(events.iter().filter(|e| is_stopped(e)).count(), 1);
    assert_eq!(
        events.last(),
        Some(&(room.clone(), "state".to_owned(), "stopped".to_owned()))
    );
    assert!(
        events[after..].iter().all(is_stopped),
        "nothing but the final stopped follows stop: {events:?}"
    );
    assert_eq!(
        code(svc.update_account_room_network_state(room.clone(), "wifi".into())),
        codes::ACCOUNT_ROOM
    );
    svc.stop_account_room(room);
}

#[test]
fn shutdown_ends_a_held_call_and_refuses_every_later_one() {
    let svc = service();
    let f = fake(vec![(0, "")]);
    let (svc2, url) = (Arc::clone(&svc), f.url.clone());
    let held = std::thread::spawn(move || {
        svc2.start_device_login(
            encode_b64url(&PHONE_KEY),
            url,
            "google".into(),
            "x".into(),
            60_000,
        )
    });
    // The fake proves the request arrived before shutdown runs.
    f.seen
        .recv_timeout(Duration::from_secs(10))
        .expect("the held request arrived");
    let started = Instant::now();
    svc.shutdown();
    let out = held.join().unwrap();
    assert_eq!(code(out), codes::RS_SHUT_DOWN);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        code(svc.poll_device_token(encode_b64url(&PHONE_KEY), f.url, "c".into(), 1_000)),
        codes::RS_SHUT_DOWN
    );
    let sink = Arc::new(Sink::default());
    assert_eq!(
        code(svc.subscribe_account_room(
            encode_b64url(&PHONE_KEY),
            "a".into(),
            ROOM_KEY_B64.into(),
            "http://127.0.0.1:9".into(),
            String::new(),
            sink
        )),
        codes::RS_SHUT_DOWN
    );
    svc.shutdown();
}

#[test]
fn identities_round_trip_and_bad_input_is_refused_without_echoing_it() {
    let made = pen_pairing_new_identity().unwrap();
    let key = made.noise_key_b64.clone().unwrap();
    let again = pen_pairing_identity_from_noise_key(key).unwrap();
    assert_eq!(
        (again.node_id, again.noise_pub_b64, again.sign_pub_b64),
        (made.node_id, made.noise_pub_b64, made.sign_pub_b64)
    );
    assert_eq!(
        again.noise_key_b64, None,
        "a derived identity never returns the key"
    );
    let vector = PenIdentity::from_phone_noise_key(PHONE_KEY).unwrap();
    let derived = pen_pairing_identity_from_noise_key(encode_b64url(&PHONE_KEY)).unwrap();
    assert_eq!(
        (derived.node_id, derived.sign_pub_b64),
        (vector.node_id(), vector.sign_pub_b64())
    );

    let e = pen_pairing_identity_from_noise_key("SECRET-SENTINEL".into()).unwrap_err();
    assert_eq!(e.code(), codes::INVALID_ARGUMENT);
    assert!(!e.message().contains("SENTINEL"));

    let svc = service();
    let mut d = PenServiceDial {
        node_id: "n".into(),
        remote_noise_pub_b64: encode_b64url(&[1u8; 32]),
        local_noise_key_b64: "SECRET-SENTINEL".into(),
        relays: vec!["http://127.0.0.1:9".into()],
        direct: vec![],
        service: String::new(),
        timeout_ms: 1_000,
    };
    let e = svc.fetch_account_room_key(d.clone()).unwrap_err();
    assert_eq!(e.code(), codes::INVALID_ARGUMENT);
    assert!(!e.message().contains("SENTINEL") && !format!("{d:?}").contains("SENTINEL"));
    d.local_noise_key_b64 = encode_b64url(&PHONE_KEY);
    d.relays.clear();
    assert_eq!(
        code(svc.fetch_account_room_key(d.clone())),
        codes::INVALID_ARGUMENT,
        "a route is required"
    );
    d.relays = vec!["http://127.0.0.1:9".into()];
    d.timeout_ms = 0;
    assert_eq!(
        code(svc.fetch_account_room_key(d.clone())),
        codes::INVALID_ARGUMENT
    );
    d.timeout_ms = 2_000;
    // Nobody listens there: a dial failure, mapped like the Go bridge's openFailure.
    assert_eq!(
        code(svc.pair_open(d.clone(), encode_b64url(&[2u8; 32]))),
        codes::OPEN
    );
    assert_eq!(
        code(svc.pair_request(
            "pp-404".into(),
            "GET".into(),
            "/".into(),
            String::new(),
            1_000
        )),
        codes::PAIR_REQUEST
    );
    svc.pair_close("pp-404".into());
    // A call from inside an async runtime is refused instead of panicking the runtime.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let inside = rt.block_on(async { svc.fetch_account_room_key(d) });
    assert_eq!(code(inside), codes::RS_FAULT);
    svc.shutdown();
}
