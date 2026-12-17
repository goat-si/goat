//! T4 for lane P1-A: Go's own initiator (\`pen/conformance-vectors/host/cmd/initiator\`, which runs
//! \`session.InitiateHandshake\` and \`Confirm\` from \`pen/internal/session\`) against the Rust responder
//! (\`goat2_pen_proto::responder\`) for every kind (0x01 session, 0x03 join and service-pair, 0x04 account and
//! account-phone), the PQ policies on both sides (prefer, require, off), rekey on, off and across the 65536 boundary, and
//! the refusals (explained \`unlisted\` and \`unregistered\`, plain 4401, 4429, a wrong join PSK, a bad PSK, PQ mismatch both
//! ways), plus the known payload difference of blueprint X-1.
//!
//! The fixture is built from this checkout once per test binary (as \`goat2-mobile-transport\`'s
//! \`svc_l2b_relay_interop.rs\` builds the Go relay). Each child runs with the host's runtime variables scrubbed
//! (AGENTS.md self-hosting rule) and needs no data home. The test waits (bounded) for the child's ready line before it
//! arms the case's deadline (AGENTS.md fake-child rule), and a watchdog kills a child that outlives it.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_pen_proto::identity::{PenIdentity, decode_key_32};
use goat2_pen_proto::noise::{
    KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, LEGACY_REKEY_INTERVAL, NEGOTIATED_REKEY_INTERVAL,
    PqMode, SessionPayload, encode_payload_with_offer, invite_id, join_psk, service_invite_id,
    service_psk,
};
use goat2_pen_proto::responder::route::{Facts, MemberStream, Route, route};
use goat2_pen_proto::responder::{Admit, Confirm, Message1, ResponderPolicy, read_message1};
use goat2_pen_proto::wire::{ChannelTag, close_code};
use serde_json::{Value, json};

/// How long a child may take to print its ready line (it is already built).
const READY_WAIT: Duration = Duration::from_secs(60);
/// One case's bound once the child is ready; the 66,000-record cases take a few seconds.
const CASE_DEADLINE: Duration = Duration::from_secs(120);
const CLOSE_MARK: u32 = 0xFFFF_FFFF;

fn pen_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen")
}

/// Builds the Go initiator fixture from this checkout once per test binary.
fn initiator_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p1a-go-initiator");
        let mut build = Command::new("go");
        build.current_dir(pen_dir()).args([
            "build",
            "-o",
            out.to_str().expect("utf8 path"),
            "./conformance-vectors/host/cmd/initiator",
        ]);
        goat2_engine_api::process::scrub_host_runtime_env(&mut build);
        let status = build
            .status()
            .expect("invoke go build for the initiator fixture");
        assert!(
            status.success(),
            "go build of conformance-vectors/host/cmd/initiator failed"
        );
        out
    })
    .clone()
}

enum Frame {
    Data(Vec<u8>),
    Close(u16),
    Eof,
}

/// Kills and reaps the child on every exit path, a panic included, unless it already exited and was reaped.
struct ChildGuard(Arc<Mutex<Child>>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let mut child = match self.0.lock() {
            Ok(c) => c,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Peer {
    child: ChildGuard,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: Receiver<String>,
    noise_pub: [u8; 32],
    done: mpsc::Sender<()>,
}

impl Peer {
    fn spawn(case: &Value) -> Self {
        let mut cmd = Command::new(initiator_bin());
        cmd.arg("-case")
            .arg(case.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let mut child = cmd.spawn().expect("spawn the Go initiator");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let stderr = child.stderr.take().expect("stderr");
        // From here on the guard kills and reaps the child, also when the ready wait below fails.
        let child = ChildGuard(Arc::new(Mutex::new(child)));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        // The child proves it started before any deadline is armed.
        let ready = rx
            .recv_timeout(READY_WAIT)
            .expect("the initiator's ready line");
        let key = ready
            .strip_prefix("initiator-ready ")
            .unwrap_or_else(|| panic!("ready line: {ready}"));
        let noise_pub = decode_key_32(key).expect("initiator key");
        let (done, done_rx) = mpsc::channel::<()>();
        let watched = Arc::clone(&child.0);
        std::thread::spawn(move || {
            if done_rx.recv_timeout(CASE_DEADLINE) == Err(mpsc::RecvTimeoutError::Timeout) {
                let _ = watched.lock().map(|mut c| c.kill());
            }
        });
        Self {
            child,
            stdin,
            stdout,
            stderr: rx,
            noise_pub,
            done,
        }
    }

    fn read(&mut self) -> Frame {
        let mut head = [0u8; 4];
        if self.stdout.read_exact(&mut head).is_err() {
            return Frame::Eof;
        }
        let n = u32::from_be_bytes(head);
        if n == CLOSE_MARK {
            let mut code = [0u8; 2];
            return match self.stdout.read_exact(&mut code) {
                Ok(()) => Frame::Close(u16::from_be_bytes(code)),
                Err(_) => Frame::Eof,
            };
        }
        let mut body = vec![0u8; n as usize];
        match self.stdout.read_exact(&mut body) {
            Ok(()) => Frame::Data(body),
            Err(_) => Frame::Eof,
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let mut out = Vec::with_capacity(4 + bytes.len());
        out.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
        out.extend_from_slice(bytes);
        let _ = self.stdin.write_all(&out).and_then(|()| self.stdin.flush());
    }

    fn close(&mut self, code: u16) {
        let mut out = CLOSE_MARK.to_be_bytes().to_vec();
        out.extend_from_slice(&code.to_be_bytes());
        let _ = self.stdin.write_all(&out).and_then(|()| self.stdin.flush());
    }

    /// The child's result line, then its exit.
    fn finish(self) -> Value {
        let Self {
            child,
            stdin,
            stderr,
            done,
            ..
        } = self;
        drop(stdin);
        let line = loop {
            let line = stderr
                .recv_timeout(CASE_DEADLINE)
                .expect("the initiator's result line");
            if let Some(json) = line.strip_prefix("initiator-result ") {
                break json.to_owned();
            }
        };
        // The child closes stderr when it exits: wait for that without holding the child, so the watchdog can still
        // kill a child that hangs, then reap it.
        while stderr.recv_timeout(CASE_DEADLINE).is_ok() {}
        let status = child
            .0
            .lock()
            .expect("child")
            .wait()
            .expect("wait for the initiator");
        let _ = done.send(());
        assert!(status.success(), "initiator exit: {status}");
        serde_json::from_str(&line).expect("result JSON")
    }
}

/// What the Rust responder saw.
#[derive(Debug, Default)]
struct Seen {
    /// The responder closed with this code (before or during the confirmation).
    closed: Option<u16>,
    /// The initiator closed with this code.
    peer_closed: Option<u16>,
    explained: bool,
    hybrid: bool,
    rekey_interval: u64,
    kind: u8,
    raise_queue: bool,
    handshake_hash: String,
    echoed: usize,
    remote_matches: bool,
}

/// Run the Rust responder for one case. \`decide\` sees message 1 as read.
fn respond(
    peer: &mut Peer,
    node: &PenIdentity,
    pq: PqMode,
    decide: impl FnOnce(&Message1) -> Admit,
) -> Seen {
    let mut seen = Seen::default();
    let Frame::Data(msg1) = peer.read() else {
        panic!("no message 1")
    };
    let policy = ResponderPolicy {
        channel: ChannelTag::Release,
        node_id: node.node_id(),
        pq,
    };
    let m1 = match read_message1(&policy, node, &msg1) {
        Ok(m1) => m1,
        Err(close) => {
            peer.close(close.code);
            seen.closed = Some(close.code);
            return seen;
        }
    };
    seen.remote_matches = *m1.remote_static() == peer.noise_pub;
    let decision = decide(&m1);
    let answer = match m1.answer(node, decision) {
        Ok(a) => a,
        Err(close) => {
            if let Some(m2) = &close.message2 {
                peer.send(m2);
                seen.explained = true;
            }
            peer.close(close.code);
            seen.closed = Some(close.code);
            return seen;
        }
    };
    peer.send(&answer.message2);
    let mut confirming = answer.confirming;
    let mut est = loop {
        match peer.read() {
            Frame::Data(rec) => match confirming.on_record(&rec) {
                Confirm::More(c) => confirming = *c,
                Confirm::Established(e) => break e,
                Confirm::Close(c) => {
                    peer.close(c.code);
                    seen.closed = Some(c.code);
                    return seen;
                }
            },
            Frame::Close(code) => {
                seen.peer_closed = Some(code);
                return seen;
            }
            Frame::Eof => return seen,
        }
    };
    seen.hybrid = est.session.hybrid;
    seen.rekey_interval = est.session.rekey_interval;
    seen.kind = est.kind;
    seen.raise_queue = est.raise_queue;
    seen.handshake_hash = est
        .session
        .handshake_hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    loop {
        match peer.read() {
            Frame::Data(ct) => {
                let pt = est
                    .session
                    .recv
                    .decrypt_record(&ct)
                    .expect("decrypt the initiator's record");
                let text = String::from_utf8(pt).expect("utf8");
                assert_eq!(text, format!("ping {}", seen.echoed));
                let reply = est
                    .session
                    .send
                    .encrypt_record(format!("pong {}", seen.echoed).as_bytes())
                    .unwrap();
                peer.send(&reply);
                seen.echoed += 1;
            }
            Frame::Close(code) => {
                seen.peer_closed = Some(code);
                break;
            }
            Frame::Eof => break,
        }
    }
    seen
}

struct Node {
    id: PenIdentity,
}

impl Node {
    fn new() -> Self {
        Self {
            id: PenIdentity::from_seeds([0x11; 32], [0x22; 32]).expect("node"),
        }
    }

    fn case(
        &self,
        kind: u8,
        pq: &str,
        payload: Value,
        psk: Option<&[u8]>,
        records: usize,
    ) -> Value {
        let mut c = json!({
            "nodeId": self.id.node_id(),
            "noisePub": self.id.noise_pub_b64(),
            "kind": kind,
            "pq": pq,
            "payload": payload,
            "records": records,
        });
        if let Some(psk) = psk {
            c["psk"] = json!(psk.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        c
    }

    fn run(
        &self,
        case: Value,
        pq: PqMode,
        decide: impl FnOnce(&Message1) -> Admit,
    ) -> (Seen, Value) {
        let mut peer = Peer::spawn(&case);
        let seen = respond(&mut peer, &self.id, pq, decide);
        let result = peer.finish();
        (seen, result)
    }
}

fn member() -> Facts {
    Facts {
        member: true,
        ..Facts::default()
    }
}

fn accept_routed(facts: Facts) -> impl FnOnce(&Message1) -> Admit {
    move |m1| {
        assert_ne!(
            route(m1.kind(), m1.payload(), facts),
            Route::Refuse,
            "route refused {:?}",
            m1.payload()
        );
        Admit::Accept { psk: None }
    }
}

fn assert_ok(label: &str, seen: &Seen, result: &Value, hybrid: bool, rekey: u64, records: usize) {
    assert_eq!(result["ok"], json!(true), "{label}: {result}");
    assert!(seen.remote_matches, "{label}: remote static");
    assert_eq!(seen.hybrid, hybrid, "{label}: Rust hybrid");
    assert_eq!(
        result["hybrid"].as_bool().unwrap_or(false),
        hybrid,
        "{label}: Go hybrid"
    );
    assert_eq!(seen.rekey_interval, rekey, "{label}: rekey interval");
    assert_eq!(
        result["handshakeHash"].as_str(),
        Some(seen.handshake_hash.as_str()),
        "{label}: h"
    );
    assert_eq!(seen.echoed, records, "{label}: records");
    assert_eq!(
        seen.peer_closed,
        Some(close_code::NORMAL),
        "{label}: Go's close"
    );
}

fn assert_refused(label: &str, result: &Value, code: u16) {
    assert_eq!(result["ok"], json!(false), "{label}: {result}");
    assert_eq!(
        result["code"].as_u64(),
        Some(u64::from(code)),
        "{label}: {result}"
    );
}

#[test]
fn go_initiator_kind_session_every_pq_pairing() {
    let node = Node::new();
    let tcp = || json!({"v": 1, "stream": "tcp", "port": 22});
    // (initiator policy, responder policy, hybrid expected)
    for (init, resp, hybrid) in [
        ("prefer", PqMode::Prefer, true),
        ("require", PqMode::Prefer, true),
        ("prefer", PqMode::Require, true),
        ("require", PqMode::Require, true),
        ("off", PqMode::Prefer, false),
        ("prefer", PqMode::Off, false),
        ("off", PqMode::Off, false),
    ] {
        let label = format!("session tcp {init}/{resp:?}");
        let (seen, result) = node.run(node.case(KIND_SESSION, init, tcp(), None, 3), resp, |m1| {
            assert_eq!(
                route(m1.kind(), m1.payload(), member()),
                Route::Member(MemberStream::Tcp { port: 22 })
            );
            Admit::Accept { psk: None }
        });
        assert_ok(&label, &seen, &result, hybrid, NEGOTIATED_REKEY_INTERVAL, 3);
        assert_eq!(seen.kind, KIND_SESSION);
        assert!(seen.raise_queue);
    }
}

#[test]
fn go_initiator_pq_mismatch_both_ways() {
    let node = Node::new();
    let tcp = json!({"v": 1, "stream": "tcp", "port": 22});
    // The Go initiator requires PQ and the Rust node is off: Go refuses the classical message 2 (4400, PQ_REQUIRED).
    let (seen, result) = node.run(
        node.case(KIND_SESSION, "require", tcp.clone(), None, 1),
        PqMode::Off,
        accept_routed(member()),
    );
    assert_refused("go require / rust off", &result, close_code::CRYPTO);
    assert_eq!(result["pqRequired"], json!(true));
    assert_eq!(seen.peer_closed, Some(close_code::CRYPTO));
    // The Rust node requires PQ and the Go initiator is off: refused before admission with 4400, never 4401.
    let (seen, result) = node.run(
        node.case(KIND_SESSION, "off", tcp, None, 1),
        PqMode::Require,
        |_| panic!("a classical initiator must be refused before admission"),
    );
    assert_eq!(seen.closed, Some(close_code::CRYPTO));
    assert_refused("go off / rust require", &result, close_code::CRYPTO);
}

#[test]
fn go_initiator_join_and_service_pair() {
    let node = Node::new();
    let secret = [0x5a; 32];
    let id = invite_id(ChannelTag::Release, &secret);
    let psk = join_psk(
        ChannelTag::Release,
        &secret,
        &node.id.node_id(),
        node.id.noise_pub(),
    )
    .to_vec();
    let join = json!({"v": 1, "stream": "join", "invite": id, "name": "joiner"});
    for (init, resp, hybrid) in [
        ("prefer", PqMode::Prefer, true),
        ("off", PqMode::Prefer, false),
        ("prefer", PqMode::Off, false),
    ] {
        let label = format!("join {init}/{resp:?}");
        let want = psk.clone();
        let (seen, result) = node.run(
            node.case(KIND_JOIN, init, join.clone(), Some(&psk), 3),
            resp,
            |m1| {
                let Route::Join { invite } = route(m1.kind(), m1.payload(), Facts::default())
                else {
                    panic!("join route")
                };
                assert_eq!(invite, invite_id(ChannelTag::Release, &secret));
                Admit::accept_with_psk(&want)
            },
        );
        assert_ok(&label, &seen, &result, hybrid, NEGOTIATED_REKEY_INTERVAL, 3);
        assert_eq!(seen.kind, KIND_JOIN);
    }
    // The initiator holds another secret: its message 2 check fails (4400 on the Go side, bad message 2).
    let mut wrong = psk.clone();
    wrong[0] ^= 1;
    let right = psk.clone();
    let (seen, result) = node.run(
        node.case(KIND_JOIN, "prefer", join.clone(), Some(&wrong), 1),
        PqMode::Prefer,
        |_| Admit::accept_with_psk(&right),
    );
    assert_refused("join wrong PSK", &result, close_code::CRYPTO);
    assert_eq!(result["badMessage2"], json!(true));
    assert_eq!(seen.peer_closed, Some(close_code::CRYPTO));
    // The node admits without a usable PSK: 4401 (Go's SetPresharedKey failure).
    let (seen, result) = node.run(
        node.case(KIND_JOIN, "prefer", join, Some(&psk), 1),
        PqMode::Prefer,
        |_| Admit::accept_with_psk(&[1; 31]),
    );
    assert_eq!(seen.closed, Some(close_code::NOT_ADMITTED));
    assert_refused("join bad PSK", &result, close_code::NOT_ADMITTED);

    // A service pairing: kind 0x03, the service PSK.
    let svc_secret = [0x6b; 32];
    let svc_id = service_invite_id(ChannelTag::Release, &svc_secret);
    let svc_psk = service_psk(
        ChannelTag::Release,
        &svc_secret,
        &node.id.node_id(),
        node.id.noise_pub(),
        "goat2",
    )
    .to_vec();
    let pair = json!({"v": 1, "stream": "service-pair", "invite": svc_id, "name": "goat2"});
    let want = svc_psk.clone();
    let (seen, result) = node.run(
        node.case(KIND_JOIN, "prefer", pair, Some(&svc_psk), 3),
        PqMode::Prefer,
        |m1| {
            assert_eq!(
                route(m1.kind(), m1.payload(), Facts::default()),
                Route::ServicePair
            );
            Admit::accept_with_psk(&want)
        },
    );
    assert_ok(
        "service-pair",
        &seen,
        &result,
        true,
        NEGOTIATED_REKEY_INTERVAL,
        3,
    );
}

#[test]
fn go_initiator_account_kinds() {
    let node = Node::new();
    for (payload, label) in [
        (
            json!({"v": 1, "stream": "account", "name": "box-1"}),
            "account",
        ),
        (
            json!({"v": 1, "stream": "account-phone", "name": "Phone"}),
            "account-phone",
        ),
    ] {
        let (seen, result) = node.run(
            node.case(KIND_ACCOUNT, "prefer", payload, None, 2),
            PqMode::Prefer,
            accept_routed(Facts::default()),
        );
        assert_ok(label, &seen, &result, true, NEGOTIATED_REKEY_INTERVAL, 2);
        assert_eq!(seen.kind, KIND_ACCOUNT);
        assert!(
            !seen.raise_queue,
            "{label}: kind 0x04 keeps the small queue"
        );
    }
}

#[test]
fn go_initiator_refusals() {
    let node = Node::new();
    let asking = json!({"v": 1, "stream": "service", "name": "goat2", "refusal": 1});
    for reason in ["unlisted", "unregistered"] {
        let (seen, result) = node.run(
            node.case(KIND_SESSION, "prefer", asking.clone(), None, 0),
            PqMode::Prefer,
            |m1| {
                assert_eq!(
                    route(m1.kind(), m1.payload(), Facts::default()),
                    Route::Client
                );
                Admit::Explain {
                    reason: reason.into(),
                }
            },
        );
        assert!(seen.explained, "{reason}: message 2 sent");
        assert_eq!(seen.closed, Some(close_code::NOT_ADMITTED));
        assert_refused(reason, &result, close_code::NOT_ADMITTED);
        assert_eq!(result["refused"], json!(reason));
    }
    // A phone that did not ask gets the plain 4401.
    let plain = json!({"v": 1, "stream": "service", "name": "goat2"});
    let (seen, result) = node.run(
        node.case(KIND_SESSION, "prefer", plain.clone(), None, 0),
        PqMode::Prefer,
        |_| Admit::Explain {
            reason: "unlisted".into(),
        },
    );
    assert!(!seen.explained);
    assert_refused("not asked", &result, close_code::NOT_ADMITTED);
    assert_eq!(result.get("refused"), None);
    // A plain refusal and a full phone slot.
    for code in [0, close_code::CAPS] {
        let (seen, result) = node.run(
            node.case(KIND_SESSION, "prefer", asking.clone(), None, 0),
            PqMode::Prefer,
            |_| Admit::Refuse { code },
        );
        let want = if code == 0 {
            close_code::NOT_ADMITTED
        } else {
            code
        };
        assert!(!seen.explained);
        assert_eq!(seen.closed, Some(want));
        assert_refused("refuse", &result, want);
    }
    // A member's stream the node does not serve.
    let (_, result) = node.run(
        node.case(
            KIND_SESSION,
            "prefer",
            json!({"v": 1, "stream": "nope"}),
            None,
            0,
        ),
        PqMode::Prefer,
        |m1| {
            assert_eq!(route(m1.kind(), m1.payload(), member()), Route::Refuse);
            Admit::Refuse { code: 0 }
        },
    );
    assert_refused("unknown stream", &result, close_code::NOT_ADMITTED);
}

/// A service name just long enough that Go's initiator drops its rekey offer (and, longer, its PQ offer) to stay under
/// the 2048-byte payload cap (\`session.go:323-359\`). The Rust mirror of that rule is pinned by \`01\`'s \`payloadOverflow\`.
fn name_where(keep_pq: bool) -> String {
    (1900..2048)
        .map(|n| "a".repeat(n))
        .find(|name| {
            let (line, pq) = encode_payload_with_offer(
                &SessionPayload::service(name.clone(), false),
                PqMode::Prefer,
                true,
            )
            .expect("fits without offers");
            let line = String::from_utf8(line).unwrap();
            !line.contains("\"rekey\"") && pq == keep_pq && line.contains("mlkem768") == keep_pq
        })
        .expect("a boundary name")
}

#[test]
fn go_initiator_rekey_off_and_pq_dropped_at_the_payload_cap() {
    let node = Node::new();
    let (seen, result) = node.run(
        node.case(
            KIND_SESSION,
            "prefer",
            json!({"v": 1, "stream": "service", "name": name_where(true)}),
            None,
            3,
        ),
        PqMode::Prefer,
        |m1| {
            assert_eq!(m1.rekey_interval(), LEGACY_REKEY_INTERVAL);
            assert!(m1.offered_pq());
            Admit::Accept { psk: None }
        },
    );
    assert_ok(
        "rekey dropped",
        &seen,
        &result,
        true,
        LEGACY_REKEY_INTERVAL,
        3,
    );
    let (seen, result) = node.run(
        node.case(
            KIND_SESSION,
            "prefer",
            json!({"v": 1, "stream": "service", "name": name_where(false)}),
            None,
            3,
        ),
        PqMode::Prefer,
        |m1| {
            assert!(!m1.offered_pq());
            Admit::Accept { psk: None }
        },
    );
    assert_ok(
        "rekey and PQ dropped",
        &seen,
        &result,
        false,
        LEGACY_REKEY_INTERVAL,
        3,
    );
}

/// 66,000 records each way cross the negotiated 65,536-record rekey in both directions, classical and hybrid.
#[test]
fn go_initiator_records_cross_the_rekey_boundary() {
    let node = Node::new();
    for (pq, hybrid) in [("prefer", true), ("off", false)] {
        let (seen, result) = node.run(
            node.case(
                KIND_SESSION,
                pq,
                json!({"v": 1, "stream": "mesh"}),
                None,
                66_000,
            ),
            PqMode::Prefer,
            accept_routed(member()),
        );
        assert_ok(
            &format!("rekey {pq}"),
            &seen,
            &result,
            hybrid,
            NEGOTIATED_REKEY_INTERVAL,
            66_000,
        );
    }
}

/// Blueprint X-1 / devlog P1-A-D3: a payload with a case-variant member, which Go's \`encoding/json\` reads and the phone's
/// \`SessionPayload\` refuses, closes 4400 here (a Go responder would route it). Removed when X-1 lands.
#[test]
fn go_initiator_non_canonical_payload_is_the_known_difference() {
    let node = Node::new();
    let mut case = node.case(
        KIND_SESSION,
        "prefer",
        json!({"v": 1, "stream": "tcp"}),
        None,
        0,
    );
    case["rawPayload"] = json!({"v": 1, "Stream": "tcp", "port": 22});
    let (seen, result) = node.run(case, PqMode::Prefer, |_| panic!("not admitted"));
    assert_eq!(seen.closed, Some(close_code::CRYPTO));
    assert_refused("Stream (case variant)", &result, close_code::CRYPTO);
}
