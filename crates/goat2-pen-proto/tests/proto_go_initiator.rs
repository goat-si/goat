//! T4 for lane P1-A: Go's own initiator against the Rust responder (`goat2_pen_proto::responder`) for every kind (0x01
//! session, 0x03 join and service-pair, 0x04 account and account-phone), the PQ policies on both sides (prefer, require,
//! off), rekey on, off and across the 65536 boundary, and the refusals (explained `unlisted` and `unregistered`, plain
//! 4401, 4429, a wrong join PSK, a bad PSK, PQ mismatch both ways), plus the known payload difference of blueprint X-1.
//!
//! `go_recorded/proto_go_initiator.json` holds real sessions with Go's initiator (`pen/conformance-vectors/host/cmd/initiator`
//! on `session.InitiateHandshake` and `Confirm`, built at goat2 2b747c0bf5): each case, Go's fresh Noise key, every frame both
//! ways and what Go reported at the end. The responder ran with the fixed ephemeral key and ML-KEM seed below, so the replay
//! hands it Go's frames and requires, byte for byte, the frames Go accepted then.
//!
//! The two sessions of 66,000 records keep their handshake and one SHA-256 per direction. Go's `ping <i>` records are
//! made again with the session's receive key, and the digest proves that they are the bytes Go sent.

use std::collections::VecDeque;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::{
    CipherState, KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, LEGACY_REKEY_INTERVAL,
    NEGOTIATED_REKEY_INTERVAL, PqMode, SessionPayload, encode_payload_with_offer, invite_id,
    join_psk, service_invite_id, service_psk,
};
use goat2_pen_proto::responder::route::{Facts, MemberStream, Route, route};
use goat2_pen_proto::responder::{Admit, Confirm, Message1, ResponderPolicy, read_message1};
use goat2_pen_proto::wire::{ChannelTag, close_code};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The responder's ephemeral private key and ML-KEM-768 seed while Go was recorded.
const EPHEMERAL: [u8; 32] = [0x33; 32];
const MLKEM_SEED: [u8; 64] = [0x44; 64];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Frame {
    Data(Vec<u8>),
    Close(u16),
}

impl Frame {
    /// A recorded frame: the hex of its bytes, or `close <code>`.
    fn recorded(v: &Value) -> Self {
        let s = v.as_str().expect("a frame");
        match s.strip_prefix("close ") {
            Some(code) => Self::Close(code.parse().expect("a close code")),
            None => Self::Data(unhex(s)),
        }
    }

    /// Adds the frame as it stood on the initiator's pipe.
    fn hash_into(&self, h: &mut Sha256) {
        match self {
            Self::Data(b) => {
                h.update(u32::try_from(b.len()).unwrap().to_be_bytes());
                h.update(b);
            }
            Self::Close(code) => {
                h.update([0xff; 4]);
                h.update(code.to_be_bytes());
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "hex has an odd length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("recorded hex"))
        .collect()
}

/// The `ping <i>` records of a long session.
struct Pings {
    cipher: Option<CipherState>,
    next: usize,
    count: usize,
    close: Option<Frame>,
}

/// Go's end of one recorded session.
struct Peer {
    noise_pub: [u8; 32],
    from_go: VecDeque<Frame>,
    to_go: VecDeque<Frame>,
    pings: Option<Pings>,
    from_go_sha256: Sha256,
    to_go_sha256: Sha256,
}

impl Peer {
    fn new(session: &Value) -> Self {
        let frames = |name: &str| {
            let all = session[name].as_array().expect("frames");
            all.iter().map(Frame::recorded).collect()
        };
        let records = &session["records"];
        Self {
            noise_pub: unhex(session["goNoisePub"].as_str().unwrap())
                .try_into()
                .expect("a key"),
            from_go: frames("fromGo"),
            to_go: frames("toGo"),
            pings: records["count"].as_u64().map(|n| Pings {
                cipher: None,
                next: 0,
                count: usize::try_from(n).unwrap(),
                close: Some(Frame::recorded(&records["close"])),
            }),
            from_go_sha256: Sha256::new(),
            to_go_sha256: Sha256::new(),
        }
    }

    /// Go's next frame; None at its end.
    fn read(&mut self) -> Option<Frame> {
        let frame = match (self.from_go.pop_front(), &mut self.pings) {
            (Some(f), _) => f,
            (None, None) => return None,
            (None, Some(p)) if p.next < p.count => {
                let cipher = p.cipher.as_mut().expect("the session is open");
                let ping = format!("ping {}", p.next);
                p.next += 1;
                Frame::Data(cipher.encrypt_record(ping.as_bytes()).unwrap())
            }
            (None, Some(p)) => p.close.take()?,
        };
        frame.hash_into(&mut self.from_go_sha256);
        Some(frame)
    }

    fn sent(&mut self, frame: Frame) {
        frame.hash_into(&mut self.to_go_sha256);
        match self.to_go.pop_front() {
            Some(accepted) => assert_eq!(frame, accepted, "the frame Go accepted"),
            None => assert!(self.pings.is_some(), "more than Go was sent: {frame:?}"),
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.sent(Frame::Data(bytes.to_vec()));
    }

    fn close(&mut self, code: u16) {
        self.sent(Frame::Close(code));
    }

    /// The session is open: a long one makes Go's records with `key`, whose next nonce is `nonce`.
    fn opened(&mut self, key: &[u8; 32], nonce: u64, rekey_interval: u64) {
        if let Some(p) = &mut self.pings {
            p.cipher = Some(CipherState::new(*key, nonce, rekey_interval));
        }
    }

    /// Both ends sent everything that was recorded, and a long session's records are the recorded bytes.
    fn finish(self, session: &Value) {
        assert_eq!(self.from_go, [], "Go sent more");
        assert_eq!(self.to_go, [], "Go was sent more");
        if self.pings.is_some() {
            let r = &session["records"];
            let (from, to) = (self.from_go_sha256.finalize(), self.to_go_sha256.finalize());
            assert_eq!(json!(hex(&from)), r["fromGoSha256"], "Go's records");
            assert_eq!(json!(hex(&to)), r["toGoSha256"], "the records Go accepted");
        }
    }
}

/// What the Rust responder saw.
#[derive(Clone, Debug, Default)]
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
    let Some(Frame::Data(msg1)) = peer.read() else {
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
    let seed = m1.offered_pq().then_some(MLKEM_SEED);
    let answer = match m1.answer_with(node, decision, EPHEMERAL, seed) {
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
            Some(Frame::Data(rec)) => match confirming.on_record(&rec) {
                Confirm::More(c) => confirming = *c,
                Confirm::Established(e) => break e,
                Confirm::Close(c) => {
                    peer.close(c.code);
                    seen.closed = Some(c.code);
                    return seen;
                }
            },
            Some(Frame::Close(code)) => {
                seen.peer_closed = Some(code);
                return seen;
            }
            None => return seen,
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
    peer.opened(
        est.session.recv.key_bytes(),
        est.session.recv.nonce(),
        est.session.rekey_interval,
    );
    loop {
        match peer.read() {
            Some(Frame::Data(ct)) => {
                let pt = est.session.recv.decrypt_record(&ct).unwrap_or_else(|e| {
                    panic!("decrypt the initiator's record {}: {e:?}", seen.echoed)
                });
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
            Some(Frame::Close(code)) => {
                seen.peer_closed = Some(code);
                break;
            }
            None => break,
        }
    }
    seen
}

struct Node {
    id: PenIdentity,
    /// The cases of a test are numbered, so that equal ones stay apart in the recording.
    cases: std::cell::Cell<usize>,
}

impl Node {
    fn new() -> Self {
        Self {
            id: PenIdentity::from_seeds([0x11; 32], [0x22; 32]).expect("node"),
            cases: std::cell::Cell::new(0),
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
        let number = self.cases.replace(self.cases.get() + 1);
        let mut c = json!({
            "nodeId": self.id.node_id(),
            "noisePub": self.id.noise_pub_b64(),
            "kind": kind,
            "pq": pq,
            "payload": payload,
            "records": records,
            "recordId": number,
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
        let pq_name = match pq {
            PqMode::Prefer => "prefer",
            PqMode::Require => "require",
            PqMode::Off => "off",
        };
        let all: Vec<Value> =
            serde_json::from_str(include_str!("go_recorded/proto_go_initiator.json")).unwrap();
        let session = all
            .iter()
            .find(|s| s["case"] == case && s["responderPq"] == pq_name)
            .unwrap_or_else(|| panic!("no recording of {pq_name} {case}"));
        let mut peer = Peer::new(session);
        let seen = respond(&mut peer, &self.id, pq, decide);
        peer.finish(session);
        (seen, session["result"].clone())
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
