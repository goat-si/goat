//! Control-socket conformance against the Go corpus pen/conformance-vectors/host/proto-control.json.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_pen_proto::control::{
    self, Line, Request, answers, bound, codejoin, goencode, gojson, goquote, holder, reply,
    snapshot, traffic,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Corpus {
    json: Vec<JsonCase>,
    errors: Vec<ErrorCase>,
    requests: Vec<RequestCase>,
    unknown_op: Vec<ErrorCase>,
    quote: Vec<QuoteCase>,
    print: Vec<u32>,
    ops: Vec<String>,
    bound: Vec<BoundCase>,
    holder: Vec<HolderCase>,
    traffic: Vec<TrafficCase>,
    follow_up: Vec<FollowUpCase>,
    replies: Vec<ReplyCase>,
}
#[derive(Deserialize)]
struct JsonCase {
    hex: String,
    valid: bool,
}
#[derive(Deserialize)]
struct ErrorCase {
    input: String,
    line: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestCase {
    hex: String,
    ok: bool,
    go_ok: bool,
    #[serde(default)]
    marshal: String,
    bound: bool,
}
#[derive(Deserialize)]
struct QuoteCase {
    hex: String,
    quoted: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoundCase {
    hex: String,
    deleting: bool,
    is_bound: bool,
    #[serde(default)]
    result: Json,
}
#[derive(Deserialize)]
struct HolderCase {
    hex: String,
    goat2: bool,
    deleting: bool,
    #[serde(default)]
    refusal: String,
    #[serde(default)]
    op: Json,
}
#[derive(Deserialize)]
struct TrafficCase {
    hex: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    report: Json,
}
#[derive(Deserialize)]
struct FollowUpCase {
    hex: Option<String>,
    op: String,
}
#[derive(Deserialize)]
struct ReplyCase {
    name: String,
    line: String,
}

fn corpus() -> Corpus {
    serde_json::from_str(include_str!(
        "../../../pen/conformance-vectors/host/proto-control.json"
    ))
    .expect("the control corpus parses")
}

fn unhex(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn show(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).into_owned()
}

#[test]
fn go_parser_and_error_encoding() {
    let corpus = corpus();
    for case in corpus.json {
        let bytes = unhex(&case.hex);
        assert_eq!(
            gojson::parse(&bytes).is_ok(),
            case.valid,
            "input prefix {:?}",
            &bytes[..bytes.len().min(100)]
        );
    }
    for case in corpus.errors {
        assert_eq!(control::error_line(&case.input), case.line.as_bytes());
    }
}

#[test]
fn go_depth_limit_and_iterative_drop() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for depth in [10_000, 10_001] {
                for (open, close) in [("[", "]"), ("{\"x\":", "}")] {
                    let document = format!("{}null{}", open.repeat(depth), close.repeat(depth));
                    let result = gojson::parse(document.as_bytes());
                    assert_eq!(result.is_ok(), depth == 10_000);
                    drop(result);
                }
            }
            // Error paths can contain already-completed deeply nested children too.
            let invalid = format!("[{}null{} ,]", "[".repeat(9_999), "]".repeat(9_999));
            assert!(gojson::parse(invalid.as_bytes()).is_err());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn long_non_ascii_line_on_a_small_stack() {
    // A request line at the 64 KiB cap made of multibyte characters and invalid bytes decodes in linear time and
    // as Go replaces bad bytes (one U+FFFD per byte).
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let unit = "\u{e9}\u{d55c}\u{1f600}";
            let mut body = Vec::new();
            let mut want = String::new();
            while body.len() + unit.len() + 2 < control::REQUEST_LINE_CAP - 16 {
                body.extend_from_slice(unit.as_bytes());
                body.extend_from_slice(b"\xff\xe2\x82");
                want.push_str(unit);
                want.push_str("\u{fffd}\u{fffd}\u{fffd}");
            }
            let line = [br#"{"name":""#.as_slice(), &body, br#""}"#].concat();
            assert!(line.len() > 60 * 1024 && line.len() < control::REQUEST_LINE_CAP);
            let request = Request::decode(&line).unwrap();
            assert_eq!(request.name, want);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn go_strings_and_order() {
    use gojson::Value;
    let value = gojson::parse(b"{\"a\":\"\\ud800\\u0041\",\"a\":\"\xff\xfe\",\"n\":1e+2}").unwrap();
    assert_eq!(
        value,
        Value::Object(vec![
            ("a".into(), Value::String("\u{fffd}A".into())),
            ("a".into(), Value::String("\u{fffd}\u{fffd}".into())),
            ("n".into(), Value::Number("1e+2".into())),
        ])
    );
}

#[test]
fn requests_decode_and_encode_as_go() {
    let corpus = corpus();
    assert!(corpus.requests.len() >= 150);
    for case in &corpus.requests {
        let line = unhex(&case.hex);
        let decoded = Request::decode(&line);
        assert_eq!(decoded.is_ok(), case.ok, "{}", show(&line));
        if let Ok(request) = &decoded {
            let encoded = goencode::marshal(request).unwrap();
            assert_eq!(show(&encoded), case.marshal, "{}", show(&line));
            assert_eq!(encoded, case.marshal.as_bytes());
        }
        // The Rust-only continue member is the only place Rust and a plain Go Request disagree.
        if case.ok != case.go_ok {
            assert!(
                String::from_utf8_lossy(&line)
                    .to_ascii_lowercase()
                    .contains("continue"),
                "{}",
                show(&line)
            );
        }
        match control::classify(&line) {
            Line::Bound => assert!(case.bound, "{}", show(&line)),
            Line::Request(_) => assert!(!case.bound && case.ok, "{}", show(&line)),
            Line::BadRequest => assert!(!case.bound && !case.ok, "{}", show(&line)),
        }
    }
}

#[test]
fn continue_member() {
    let request = Request::decode(br#"{"op":"status","Continue":true}"#).unwrap();
    assert!(request.continue_);
    assert_eq!(
        goencode::marshal(&request).unwrap(),
        br#"{"op":"status","continue":true}"#
    );
    assert!(control::side_effect_free("status") && !control::side_effect_free("stop"));
}

#[test]
fn unknown_ops_and_quote_as_go() {
    let corpus = corpus();
    assert!(corpus.unknown_op.len() >= 60);
    for case in &corpus.unknown_op {
        assert_eq!(
            show(&control::unknown_op(&case.input)),
            case.line,
            "{:?}",
            case.input
        );
    }
    for case in &corpus.quote {
        assert_eq!(
            goquote::go_quote(&unhex(&case.hex)),
            case.quoted,
            "{}",
            case.hex
        );
    }
    assert_eq!(goquote::PRINT_RANGES, corpus.print.as_slice());
    let mut ops: Vec<&str> = control::GO_OPS.to_vec();
    ops.sort_unstable();
    assert_eq!(ops, corpus.ops);
}

fn ref_op_name(op: bound::RefOp) -> &'static str {
    match op {
        bound::RefOp::Cancel => "invite.cancel",
        bound::RefOp::Status => "invite.status",
        bound::RefOp::Ack => "invite.ack",
    }
}

#[test]
fn bound_ops_as_go() {
    const NOW_NS: i128 = 1_700_000_000_000 * 1_000_000 + 123_456;
    for case in corpus().bound {
        let line = unhex(&case.hex);
        assert_eq!(
            control::is_bound_op(&line),
            case.is_bound,
            "{}",
            show(&line)
        );
        if !case.is_bound {
            continue;
        }
        let got = match bound::decode_bound(&line, case.deleting) {
            Err(error) => json!({ "error": error }),
            Ok(bound::BoundRequest::Ref { op, reference }) => json!({
                "kind": "ref",
                "op": ref_op_name(op),
                "ref": {"op": reference.op, "inviteId": reference.invite_id, "mintId": reference.mint_id},
            }),
            Ok(bound::BoundRequest::Invite { request, has }) => {
                let subject = request.subject.clone().unwrap();
                let expiry = match bound::bound_expiry(&request, &has, NOW_NS) {
                    Err(error) => json!({ "error": error }),
                    Ok(bound::Expiry::At(ms)) => json!({ "at": ms }),
                    Ok(bound::Expiry::After(ns)) => json!({ "afterNs": ns }),
                };
                json!({
                    "kind": "invite",
                    "has": has,
                    "request": {
                        "op": request.op, "ttlMs": request.ttl_ms, "wait": request.wait,
                        "subject": {"signPub": subject.sign_pub, "noisePub": subject.noise_pub, "name": subject.name},
                        "mintId": request.mint_id, "expiresAt": request.expires_at,
                    },
                    "expiry": expiry,
                })
            }
        };
        assert_eq!(got, case.result, "{}", show(&line));
    }
}

#[test]
fn holder_ops_as_go() {
    // The corpus holds lines nested as deep as the 4096-byte op line cap allows: they decode on a 2 MiB stack.
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(holder_corpus)
        .unwrap()
        .join()
        .unwrap();
    let now_ns = 1_000_000_000_000_i128 * 1_000_000;
    assert!(holder::invite_window_ok(1_000_000_000_001, now_ns));
    assert!(holder::invite_window_ok(1_000_000_600_000, now_ns));
    assert!(!holder::invite_window_ok(1_000_000_600_001, now_ns));
    assert!(!holder::invite_window_ok(1_000_000_000_000, now_ns));
}

fn holder_corpus() {
    let cases = corpus().holder;
    assert!(
        cases
            .iter()
            .filter(|case| case.hex.len() == 2 * holder::OP_LINE_CAP)
            .count()
            >= 6
    );
    for case in cases {
        let line = unhex(&case.hex);
        let context = holder::HolderContext {
            goat2: case.goat2,
            account_deleting: case.deleting,
        };
        match holder::parse_op(&line, context) {
            Err(refusal) => {
                assert_eq!(show(&refusal), case.refusal, "{}", show(&line));
                assert!(case.op.is_null());
            }
            Ok(parsed) => {
                assert!(case.refusal.is_empty(), "{}", show(&line));
                let mut got = serde_json::Map::new();
                got.insert("op".into(), json!(parsed.op.name()));
                if let Some(generation) = parsed.extra.generation {
                    got.insert("extra_gen".into(), json!(generation));
                }
                if let Some(id) = &parsed.extra.id {
                    got.insert("extra_id".into(), json!(id));
                }
                match &parsed.op {
                    holder::HolderOp::Clients {
                        generation,
                        clients,
                    } => {
                        got.insert("gen".into(), json!(generation));
                        let clients: Vec<Json> = clients
                            .iter()
                            .map(|c| json!({"id": c.id, "noisePub": c.noise_pub, "signPub": c.sign_pub}))
                            .collect();
                        got.insert("clients".into(), Json::Array(clients));
                    }
                    holder::HolderOp::Vouch { generation } => {
                        got.insert("gen".into(), json!(generation));
                    }
                    holder::HolderOp::Invite {
                        id,
                        psk,
                        expires_at_ms,
                    } => {
                        let psk: String = psk.iter().map(|b| format!("{b:02x}")).collect();
                        assert!(
                            !format!("{:?}", parsed.op)
                                .contains(&format!("{:?}", &psk_bytes(&parsed.op)))
                        );
                        got.insert("id".into(), json!(id));
                        got.insert("psk".into(), json!(psk));
                        got.insert("expiresAt".into(), json!(expires_at_ms));
                    }
                    holder::HolderOp::Cancel { id } => {
                        got.insert("id".into(), json!(id));
                    }
                }
                assert_eq!(Json::Object(got), case.op, "{}", show(&line));
            }
        }
    }
}

#[test]
fn traffic_reports_as_go() {
    for case in corpus().traffic {
        let line = unhex(&case.hex);
        match traffic::decode_report(&line) {
            Err(error) => assert_eq!(error, case.error, "{}", show(&line)),
            Ok(r) => {
                assert!(case.error.is_empty(), "{}", show(&line));
                let got = json!({"op": r.op, "node": r.node, "relay": r.relay, "in": r.bytes_in, "out": r.bytes_out});
                assert_eq!(got, case.report, "{}", show(&line));
            }
        }
    }
}

#[test]
fn join_code_follow_ups_as_go() {
    for case in corpus().follow_up {
        let line = case.hex.as_deref().map(unhex);
        assert_eq!(
            codejoin::follow_up_op(line.as_deref()),
            case.op,
            "{:?}",
            case.hex
        );
    }
    assert_eq!(codejoin::follow_up_error("confirm"), None);
    assert_eq!(
        codejoin::follow_up_error("").as_deref(),
        Some("cancelled: ")
    );
}

/// mesh.Member as Go encodes it (pen/internal/mesh/view.go:13-30).
#[derive(Clone, Default, Serialize)]
struct Member {
    #[serde(rename = "nodeId")]
    node_id: String,
    #[serde(rename = "signPub")]
    sign_pub: String,
    #[serde(rename = "noisePub")]
    noise_pub: String,
    name: String,
    #[serde(rename = "admittedBy", skip_serializing_if = "String::is_empty")]
    admitted_by: String,
    #[serde(rename = "hostKeys", skip_serializing_if = "Vec::is_empty")]
    host_keys: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    user: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    addrs: Vec<String>,
    #[serde(rename = "addrsN", skip_serializing_if = "is_zero")]
    addrs_n: u64,
    since: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    via: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    email: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

const NODE_A: &str = "abcdefghijklmnopqrstuvwxyz";
const NODE_B: &str = "a234567abcdefghijklmnopqrs";
const INVITE_ID: &str = "AAAAAAAAAAAAAAAA";
const FEATURES: [&str; 11] = [
    "invite.subject/1",
    "invite.cancel/1",
    "invite.mint/1",
    "invite.status/1",
    "direct.set/1",
    "direct.mode/1",
    "service.dial/1",
    "join.code.relay/1",
    "join.code.magicdns/1",
    "service.dial.direct/1",
    "service.dial.primary/1",
];

fn key(b: u8) -> String {
    URL_SAFE_NO_PAD.encode([b; 32])
}

fn members() -> (Member, Member) {
    let m1 = Member {
        node_id: NODE_A.into(),
        sign_pub: key(1),
        noise_pub: key(2),
        name: "host-1".into(),
        admitted_by: key(3),
        host_keys: vec!["ssh-ed25519 AAAA".into()],
        user: "jun".into(),
        addrs: vec!["1.2.3.4:5".into()],
        addrs_n: 3,
        since: 1_700_000_000_000,
        via: "google".into(),
        email: "a@b.c".into(),
    };
    let m2 = Member {
        node_id: NODE_B.into(),
        sign_pub: key(3),
        noise_pub: key(4),
        name: "host<2>".into(),
        since: 5,
        ..Member::default()
    };
    (m1, m2)
}

fn line<T: Serialize>(value: &T) -> Vec<u8> {
    goencode::line(value).unwrap()
}

fn status_full() -> reply::Status {
    reply::Status {
        implementation: None,
        node_id: NODE_A.into(),
        fingerprint: "fp".into(),
        name: "a<b".into(),
        relay: "wss://r".into(),
        relays: vec![
            reply::RelayState {
                url: "wss://r".into(),
                uplink: "up".into(),
                rtt_ms: 3,
                rtt_at: 4,
                source: "config".into(),
            },
            reply::RelayState {
                url: "wss://s".into(),
                uplink: "down".into(),
                ..Default::default()
            },
        ],
        uplink: "up".into(),
        mesh_id: "mesh".into(),
        members: 2,
        pid: 99,
        direct: "off".into(),
        direct_error: "e".into(),
        direct_error_code: "c".into(),
        direct_mode: "off".into(),
        lan_advice: "lan".into(),
        version: "1.2.3".into(),
        features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
        owner: Some(reply::OwnerStatus {
            owner_name: "o".into(),
            account_id: "acc".into(),
            updated_at: 7,
        }),
        sessions: vec![
            reply::SessionMeter {
                account_id: "a".into(),
                peer_id: "p".into(),
                session_id: "s".into(),
                tx_bytes: 1,
                rx_bytes: 2,
                tx_packets: 3,
                rx_packets: 4,
                closed: true,
            },
            reply::SessionMeter {
                session_id: "t".into(),
                ..Default::default()
            },
        ],
    }
}

fn rust_replies() -> BTreeMap<&'static str, Vec<u8>> {
    let (m1, m2) = members();
    let traffic = |bytes_in, bytes_out, url: &str| reply::MemberTraffic {
        bytes_in,
        bytes_out,
        relays: vec![reply::RelayTraffic {
            url: url.into(),
            bytes_in,
            bytes_out,
        }],
    };
    let ls_full = reply::LsReply {
        self_id: NODE_A.into(),
        mesh_id: "mesh".into(),
        relay: "wss://r".into(),
        uplink: "up".into(),
        members: vec![
            reply::LsMember {
                member: m1.clone(),
                fingerprint: "fp1".into(),
                is_self: true,
                online: true,
                last_seen: 7,
                admitted_by_name: "x".into(),
                relay: "wss://r".into(),
                traffic_24h: Some(traffic(1, 2, "wss://r")),
            },
            reply::LsMember {
                member: m2.clone(),
                fingerprint: "fp2".into(),
                ..Default::default()
            },
        ],
        revoked: vec![
            reply::LsRevoked {
                member: m2.clone(),
                traffic_24h: Some(traffic(3, 4, "")),
            },
            reply::LsRevoked {
                member: m1.clone(),
                traffic_24h: None,
            },
        ],
        account: Some(control::Account {
            login_url: "https://l".into(),
            login_key: control::LoginKey {
                kid: "k".into(),
                public: "p".into(),
            },
            sub: "s".into(),
            account_id: "a".into(),
            provider: "google".into(),
        }),
        locked: true,
        pending: 2,
        unforgotten: vec![reply::Unforgotten {
            node_id: NODE_B.into(),
            name: "gone".into(),
            login_url: "https://l".into(),
        }],
        save_error: "disk full".into(),
        records: 12,
        host_keys_error: "e".into(),
        relays_24h: vec![
            reply::RelayTraffic {
                url: String::new(),
                bytes_in: 3,
                bytes_out: 4,
            },
            reply::RelayTraffic {
                url: "wss://r".into(),
                bytes_in: 1,
                bytes_out: 2,
            },
        ],
        traffic_since: 99,
        traffic_reading: 1,
    };
    let invite = |id: &str, mint: &str, command: &str, windows: &str| reply::InviteReply {
        token: "tok".into(),
        relay: "wss://r".into(),
        expires_at: 9,
        command: command.into(),
        windows_command: windows.into(),
        id: id.into(),
        mint_id: mint.into(),
    };
    let request = |id: &str, expires_at, rest: (&str, &str, &str, bool)| reply::CodeJoinRequest {
        id: id.into(),
        name: rest.0.into(),
        code: rest.1.into(),
        fingerprint: rest.2.into(),
        expires_at,
        confirmed: rest.3,
    };
    let refused = |error: &str| reply::DialReply::Refused {
        error: error.into(),
    };
    let none = holder::Extra::default();
    BTreeMap::from([
        ("status_full", line(&status_full())),
        ("status_min", line(&reply::Status::default())),
        ("ls_full", line(&ls_full)),
        ("ls_empty", line(&reply::LsReply::<Member>::default())),
        (
            "watch",
            reply::WatchLine::line(
                5,
                vec![
                    reply::NameRef {
                        node_id: NODE_A.into(),
                        name: "a".into(),
                    },
                    reply::NameRef {
                        node_id: NODE_B.into(),
                        name: "b&".into(),
                    },
                ],
                vec![],
            ),
        ),
        (
            "invite_plain",
            line(&invite(
                "",
                "",
                "curl -fsSL https://r | sh -s -- 'tok'",
                "iwr https://r & x",
            )),
        ),
        ("invite_bound", line(&invite(INVITE_ID, "m-1", "c", "w"))),
        (
            "invite_cancel",
            line(&bound::InviteCancelReply {
                t: "invite-cancel".into(),
                invite_id: INVITE_ID.into(),
                mint_id: String::new(),
                state: "cancelled".into(),
            }),
        ),
        (
            "invite_ack",
            line(&bound::InviteCancelReply {
                t: "invite-ack".into(),
                invite_id: String::new(),
                mint_id: "m-1".into(),
                state: "settled".into(),
            }),
        ),
        (
            "invite_status",
            line(&bound::InviteStatus {
                t: "invite-status".into(),
                invite_id: INVITE_ID.into(),
                mint_id: "m".into(),
                state: "burned".into(),
                expires_at: 5,
                nonce: "n".into(),
                admit: "a".into(),
                member: Some(true),
            }),
        ),
        (
            "invite_status_min",
            line(&bound::InviteStatus {
                t: "invite-status".into(),
                state: "absent".into(),
                ..Default::default()
            }),
        ),
        (
            "outcome_admitted",
            reply::InviteOutcome::Admitted {
                member: m1.clone(),
                delivered: true,
            }
            .line(),
        ),
        (
            "outcome_undelivered",
            reply::InviteOutcome::Admitted {
                member: m2.clone(),
                delivered: false,
            }
            .line(),
        ),
        (
            "outcome_burned",
            reply::InviteOutcome::<Member>::Burned.line(),
        ),
        (
            "outcome_cancelled",
            reply::InviteOutcome::<Member>::Cancelled.line(),
        ),
        (
            "outcome_expired",
            reply::InviteOutcome::<Member>::Expired.line(),
        ),
        (
            "expiry_error",
            reply::invite_expiry_error_line("disk <full>"),
        ),
        (
            "dial_ready",
            reply::DialReply::Ready {
                node_id: NODE_A.into(),
                noise_pub: key(2),
                path: "pen-path v1 relay wss://r".into(),
            }
            .line(false),
        ),
        (
            "dial_failed",
            reply::DialReply::Failed {
                code: None,
                error: "node x: no route & <none>".into(),
            }
            .line(false),
        ),
        (
            "dial_failed_code",
            reply::DialReply::Failed {
                code: Some(reply::NO_DIRECT_PATH_CODE.into()),
                error: "node x publishes no direct address".into(),
            }
            .line(false),
        ),
        ("dial_busy", reply::DialReply::Busy.line(false)),
        (
            "dial_refused",
            refused("this node left the mesh or was revoked").line(false),
        ),
        (
            "registered",
            reply::registered_line("abc", "goat2", 8080, false),
        ),
        ("replaced", reply::replaced_line("abc")),
        ("code", reply::code_line("123-456", NODE_A, "relay")),
        (
            "code_joins",
            reply::code_joins_line(vec![
                request("a", 2, ("", "", "", false)),
                request("b", 1, ("", "", "", false)),
                request("a", 1, ("n", "1", "f", true)),
            ]),
        ),
        ("code_joins_empty", reply::code_joins_line(vec![])),
        (
            "code_join_answer",
            reply::code_join_answer_line("a", reply::CodeJoinAnswer::Accepted),
        ),
        (
            "rendezvous",
            line(&reply::RendezvousResult {
                t: "code-join-relay".into(),
                open: true,
                relays: 2,
                up: true,
            }),
        ),
        (
            "rendezvous_closed",
            line(&reply::RendezvousResult {
                t: "code-join-relay".into(),
                ..Default::default()
            }),
        ),
        ("clients", holder::clients_line(7)),
        ("vouched", holder::vouched_line(7)),
        (
            "holder_invite",
            holder::invite_line(INVITE_ID, &["1.2.3.4:5".into(), "[::1]:6".into()]),
        ),
        (
            "holder_invite_nodirect",
            holder::invite_line(INVITE_ID, &[]),
        ),
        (
            "invite_cancelled_live",
            holder::invite_cancelled_line(INVITE_ID, holder::CancelledWas::Live),
        ),
        (
            "invite_cancelled_absent",
            holder::invite_cancelled_line(INVITE_ID, holder::CancelledWas::Absent),
        ),
        (
            "invite_cancelled_burned",
            holder::invite_cancelled_line(INVITE_ID, holder::CancelledWas::Burned),
        ),
        (
            "invite_exhausted",
            holder::invite_spent_line(INVITE_ID, false),
        ),
        ("invite_burned", holder::invite_spent_line(INVITE_ID, true)),
        (
            "refusal_gen",
            holder::refusal_line(
                holder::CLIENTS_OP,
                &holder::Extra {
                    generation: Some(3),
                    id: None,
                },
                "a client key repeats",
            ),
        ),
        (
            "refusal_id",
            holder::refusal_line(
                holder::INVITE_OP,
                &holder::Extra {
                    generation: None,
                    id: Some(INVITE_ID.into()),
                },
                "x<y",
            ),
        ),
        (
            "refusal_none",
            holder::refusal_line("", &none, holder::REFUSED_UNKNOWN_OP),
        ),
        ("counted", traffic::COUNTED_LINE.to_vec()),
        ("stop", reply::STOP_LINE.to_vec()),
        ("bad_request", control::BAD_REQUEST_LINE.to_vec()),
    ])
}

fn psk_bytes(op: &holder::HolderOp) -> Vec<u8> {
    match op {
        holder::HolderOp::Invite { psk, .. } => psk.to_vec(),
        _ => Vec::new(),
    }
}

/// *mesh.Card as Go encodes it (pen/internal/mesh/record.go:86-88).
#[derive(Clone, Debug, Default, Serialize)]
struct Card {
    body: String,
    sig: String,
}

fn snapshot_full() -> snapshot::Snapshot {
    snapshot::Snapshot {
        generation: 7,
        mesh: "mesh".into(),
        self_id: NODE_A.into(),
        members: vec![
            snapshot::SnapshotMember {
                node_id: NODE_A.into(),
                sign_pub: key(1),
                noise_pub: key(2),
                name: "host-1".into(),
                user: "jun".into(),
                host_keys: vec!["ssh-ed25519 AAAA".into(), "ssh-rsa <b>".into()],
                online: true,
            },
            snapshot::SnapshotMember {
                node_id: NODE_B.into(),
                sign_pub: key(3),
                noise_pub: key(4),
                name: "host<2>".into(),
                ..Default::default()
            },
        ],
        revoked: vec![reply::NameRef {
            node_id: NODE_B.into(),
            name: "b&".into(),
        }],
        relays: vec![
            snapshot::SnapshotRelay {
                url: "wss://r".into(),
                uplink: "up".into(),
                source: String::new(),
            },
            snapshot::SnapshotRelay {
                url: "wss://s".into(),
                uplink: "connecting".into(),
                source: "learned".into(),
            },
        ],
        direct: "1.2.3.4:5".into(),
        direct_error: "e<".into(),
        direct_error_code: "c".into(),
        direct_mode: "lan".into(),
        lan_advice: "lan".into(),
    }
}

fn pending_full() -> answers::Pending<Card> {
    answers::Pending {
        id: "ABCD EFGH".into(),
        fingerprint: "fp".into(),
        name: "n<".into(),
        node_id: NODE_B.into(),
        sign_pub: key(3),
        email: "a@b.c".into(),
        sub: "s".into(),
        account_id: "acc".into(),
        kid: "k".into(),
        issuer: "https://l".into(),
        assertion: "assertion-secret".into(),
        at: 5,
        card: Some(Card {
            body: URL_SAFE_NO_PAD.encode(br#"{"v":1}"#),
            sig: URL_SAFE_NO_PAD.encode([1, 2, 3]),
        }),
        request_id: "r".into(),
        qr_challenge: "challenge-secret".into(),
        qr_expires_at: 6,
        qr_used: true,
        verify_code: "verify-secret".into(),
        device_os: "ios".into(),
        observed_remote_addr: "1.2.3.4:5".into(),
        host_fingerprint: "hf".into(),
        mesh_id: "mesh".into(),
        approver_node_id: NODE_A.into(),
        acct_gen: 9,
    }
}

fn join_full() -> answers::AccountMeshJoinStatus {
    answers::AccountMeshJoinStatus {
        state: "pending_approval".into(),
        mesh_id: "m".into(),
        target_mesh_id: "t".into(),
        request_id: "r".into(),
        queued_by: "q".into(),
        fingerprint: "f".into(),
        expires_at: 3,
        member_count: 4,
        reason: "why<".into(),
        blocker: "b".into(),
        can_retry: true,
        requires_sign_in: true,
        registration_pending: true,
        listed_host_count: Some(0),
        refusal_code: "denied_by_member".into(),
        denied_until_ms: 8,
        fleet_reset_supported: true,
        qr_request_id: "qr".into(),
        qr_challenge: "challenge-secret".into(),
        qr_expires_at: 5,
        qr_approver_node_id: NODE_A.into(),
        qr_pub_key_hash: "h".into(),
        qr_verify_code: "verify-secret".into(),
    }
}

fn early_full() -> answers::AccountEarlyAccess {
    answers::AccountEarlyAccess {
        status: "active".into(),
        relay_allowed: true,
        tier: "pro".into(),
        hosts_used: Some(0),
        max_hosts: 3,
        phones_used: Some(2),
        max_phones: 4,
        allow_proxy: true,
        monthly_cap_bytes: 5,
    }
}

fn account_full() -> answers::AccountStatus {
    answers::AccountStatus {
        bound: true,
        signed_in: true,
        mesh_id: "m".into(),
        acct_gen: 4,
        account_id: "a".into(),
        sub: "s".into(),
        login_url: "https://l".into(),
        provider: "google".into(),
        deleting: true,
        identities: vec![
            answers::AccountIdentity {
                provider: "google".into(),
                provider_sub: "ps".into(),
                email: "e".into(),
                display_name: "D<".into(),
                verified: true,
                linked_at: 5,
            },
            answers::AccountIdentity {
                provider: "github".into(),
                provider_sub: "x".into(),
                ..Default::default()
            },
        ],
        push_devices: vec!["d1".into(), "d2".into()],
        uplink: "up".into(),
        early_access: Some(early_full()),
        mesh_join: Some(join_full()),
        mesh_vouch: Some(answers::MeshVouchStatus {
            vouched: 1,
            limit_reached: 2,
            pending: 3,
        }),
        fleet_reset_displaced: Some(answers::FleetDisplaced {
            displaced_at_ms: 9,
            actor_node_name: "new<".into(),
        }),
    }
}

fn login_full() -> answers::AccountLoginResult {
    answers::AccountLoginResult {
        provider: "google".into(),
        login_url: "https://l".into(),
        verification_uri: "https://v?a=1&b=2".into(),
        user_code: "user-secret".into(),
        device_code: "device-secret".into(),
        interval: 5,
        expires_in: 600,
        expires_at: 7,
        native_required: true,
        intent: "fleet_reset".into(),
        message: "m".into(),
        account: account_full(),
        early_access: Some(early_full()),
        mesh_join: Some(join_full()),
    }
}

fn answer_replies() -> Vec<(&'static str, Vec<u8>)> {
    use answers::*;
    let (m1, m2) = members();
    let push = |node_id: &str, name: &str, result: &str| PushResult {
        node_id: node_id.into(),
        name: name.into(),
        result: result.into(),
    };
    let pushes = vec![
        push(NODE_A, "a", "taken"),
        push(NODE_B, "b<", "dial: refused & gone"),
    ];
    let view = PendingView {
        id: "ABCD EFGH".into(),
        fingerprint: "fp".into(),
        name: "n<".into(),
        node_id: NODE_B.into(),
        email: "a@b.c".into(),
        at: 5,
        expires_at: 6,
    };
    let admit = PhoneAccountAdmitView {
        id: "i".into(),
        device_name: "iPhone <15>".into(),
        platform: "ios".into(),
        email: "e".into(),
        code: "code-secret".into(),
        fingerprint: "f".into(),
        at: 1,
        expires_at: 2,
    };
    let event = |revoked_at, expires_at| RevokeJwtReply {
        event: RevocationEvent {
            revoked_at,
            expires_at,
            ..Default::default()
        },
        kicked: 0,
    };
    let pending_min = Pending::<Card> {
        id: "x".into(),
        ..Default::default()
    };
    vec![
        ("snapshot_full", snapshot_full().line(false)),
        ("snapshot_empty", snapshot::Snapshot::default().line(false)),
        (
            "push",
            line(&ResultsReply {
                results: Some(pushes.clone()),
            }),
        ),
        ("push_nil", line(&ResultsReply { results: None })),
        (
            "push_empty",
            line(&ResultsReply {
                results: Some(vec![]),
            }),
        ),
        (
            "bind",
            line(&BindReply {
                results: Some(pushes.clone()),
                status: reply::Status {
                    node_id: NODE_A.into(),
                    ..Default::default()
                },
            }),
        ),
        (
            "lock",
            line(&LockReply {
                locked: true,
                results: None,
            }),
        ),
        (
            "approve",
            line(&ApproveResult {
                member: m1,
                results: Some(pushes),
            }),
        ),
        (
            "approve_nil",
            line(&ApproveResult {
                member: m2,
                results: None,
            }),
        ),
        (
            "pending",
            line(&PendingReply {
                pending: Some(vec![pending_full(), pending_min]),
            }),
        ),
        ("pending_nil", line(&PendingReply::<Card> { pending: None })),
        (
            "account_pending",
            line(&RequestsReply {
                requests: vec![
                    view.clone(),
                    PendingView {
                        id: "y".into(),
                        ..Default::default()
                    },
                ],
            }),
        ),
        (
            "account_pending_empty",
            line(&RequestsReply::<PendingView> { requests: vec![] }),
        ),
        (
            "deny",
            line(&DeniedReply {
                denied: pending_full(),
            }),
        ),
        (
            "account_deny",
            line(&DeniedReply {
                denied: view.clone(),
            }),
        ),
        (
            "account_denied",
            line(&DeniedReply {
                denied: vec![
                    DeniedView {
                        id: "ABCD EFGH".into(),
                        fingerprint: "fp".into(),
                        name: "n<".into(),
                        denied_until_ms: 7,
                        strikes: 2,
                    },
                    DeniedView {
                        id: "y".into(),
                        ..Default::default()
                    },
                ],
            }),
        ),
        (
            "account_denied_empty",
            line(&DeniedReply {
                denied: Vec::<DeniedView>::new(),
            }),
        ),
        ("account_undeny", line(&ClearedReply { cleared: true })),
        (
            "coded_error",
            control::coded_error_line("why<", "recovery_code_required"),
        ),
        (
            "pending_watch",
            pending_watch_line(std::slice::from_ref(&view)),
        ),
        ("pending_watch_empty", pending_watch_line(&[])),
        (
            "phone_pending",
            line(&RequestsReply {
                requests: vec![
                    admit.clone(),
                    PhoneAccountAdmitView {
                        id: "j".into(),
                        ..Default::default()
                    },
                ],
            }),
        ),
        (
            "phone_watch",
            phone_admits_watch_line(std::slice::from_ref(&admit)),
        ),
        ("phone_watch_empty", phone_admits_watch_line(&[])),
        (
            "phone_answer",
            line(&PhoneAccountAdmitAnswer {
                id: "i".into(),
                state: "accepted".into(),
                mesh_id: "m".into(),
                acct_gen: 3,
                account_id: "a".into(),
                device_name: "d".into(),
                platform: "p".into(),
                noise_pub: key(5),
                email: "e".into(),
            }),
        ),
        (
            "phone_answer_min",
            line(&PhoneAccountAdmitAnswer {
                id: "i".into(),
                state: "absent".into(),
                ..Default::default()
            }),
        ),
        ("account_status", line(&account_full())),
        ("account_status_min", line(&AccountStatus::default())),
        (
            "account_status_nil_count",
            line(&AccountStatus {
                early_access: Some(AccountEarlyAccess::default()),
                mesh_join: Some(AccountMeshJoinStatus::default()),
                mesh_vouch: Some(MeshVouchStatus::default()),
                ..Default::default()
            }),
        ),
        ("join_refresh", line(&Some(join_full()))),
        ("join_refresh_nil", line(&None::<AccountMeshJoinStatus>)),
        ("account_login", line(&login_full())),
        ("account_login_min", line(&AccountLoginResult::default())),
        (
            "account_logout",
            line(&AccountLogoutResult {
                signed_out: true,
                had_account: true,
                mesh_bound: true,
                relay_mode: "account".into(),
                account: AccountStatus {
                    uplink: "down".into(),
                    ..Default::default()
                },
            }),
        ),
        ("account_logout_min", line(&AccountLogoutResult::default())),
        (
            "early_access",
            line(&EarlyAccessStatus {
                redeemed: true,
                account_id: "a".into(),
                status: "active".into(),
                relay_allowed: true,
                tier: "t".into(),
                cap_gib_per_month: Some(0),
                cap_bytes: 1,
                unmetered: true,
                max_hosts: Some(2),
                max_phones: Some(2),
                allow_proxy: true,
                max_rate_mib_s: 3,
                active_hosts: Some(0),
                active_phones: Some(2),
                redeemed_at: 9,
            }),
        ),
        ("early_access_min", line(&EarlyAccessStatus::default())),
        (
            "delete",
            line(&DeleteAccountResult {
                account_id: "a".into(),
                completed: true,
                deleted: true,
                needs_approval: true,
                status: "s".into(),
                message: "m".into(),
                error: "e<".into(),
                steps: vec![
                    DeleteAccountStep {
                        step: "relay".into(),
                        status: "ok".into(),
                        detail: String::new(),
                    },
                    DeleteAccountStep {
                        step: "push".into(),
                        status: "failed".into(),
                        detail: "x&y".into(),
                    },
                ],
            }),
        ),
        ("delete_min", line(&DeleteAccountResult::default())),
        (
            "qr_inspect",
            line(&AccountQrInspectResult {
                request_id: "r".into(),
                account_id: "a".into(),
                device_name: "d".into(),
                device_os: "ios".into(),
                ip_region: "KR".into(),
                email: "e".into(),
                host_fingerprint: "hf".into(),
                new_device_pub_key_hash: "h".into(),
                new_device_sign_pub: key(6),
                new_device_noise_pub: key(7),
                mesh_id: "m".into(),
                approver_node_id: NODE_A.into(),
                qr_expires_at: 8,
            }),
        ),
        ("qr_inspect_min", line(&AccountQrInspectResult::default())),
        (
            "temp_web_list",
            line(&TempWebListResult {
                sessions: vec![
                    TempWebSession {
                        session_id: "s".into(),
                        grant_id: "g".into(),
                        account_id: "a".into(),
                        mesh_id: "m".into(),
                        origin: "https://w".into(),
                        web_noise_pub: key(8),
                        approver_phone_id: "p".into(),
                        browser_label: "Safari <17>".into(),
                        ip_region: "KR".into(),
                        issued_at_ms: 1,
                        expires_at_ms: 2,
                        idle_timeout_ms: 3,
                        last_active_at_ms: 4,
                    },
                    TempWebSession {
                        session_id: "t".into(),
                        ..Default::default()
                    },
                ],
            }),
        ),
        ("temp_web_list_empty", line(&TempWebListResult::default())),
        (
            "temp_web_revoke",
            line(&TempWebRevokeResult {
                ok: true,
                revoked: 2,
                closed: 1,
            }),
        ),
        (
            "room_key",
            line(&AccountRoomKeyResult {
                account_id: "a".into(),
                mesh_id: "m".into(),
                epoch: 3,
                room_key: "room-secret".into(),
                relay_url: "wss://r".into(),
            }),
        ),
        ("room_key_min", line(&AccountRoomKeyResult::default())),
        (
            "room_rotate",
            line(&AccountRoomRotateResult {
                rotated: true,
                epoch: 4,
            }),
        ),
        ("room_rotate_min", line(&AccountRoomRotateResult::default())),
        (
            "dashboard",
            line(&DashboardReply {
                url: "http://127.0.0.1:1/#t=token-secret&x".into(),
                file: "/tmp/d.html".into(),
                expires_at: 5,
            }),
        ),
        ("dashboard_stop", line(&StoppedReply { stopped: true })),
        (
            "direct_set",
            line(&DirectSetResult {
                direct: "off".into(),
                direct_error: "e".into(),
                direct_error_code: "c".into(),
                direct_mode: "off".into(),
            }),
        ),
        (
            "direct_set_min",
            line(&DirectSetResult {
                direct: "1.2.3.4:5".into(),
                ..Default::default()
            }),
        ),
        (
            "revoke_jwt",
            line(&RevokeJwtReply {
                event: RevocationEvent {
                    epoch: "e".into(),
                    event_id: 3,
                    jti: "j".into(),
                    subject: "s".into(),
                    node_id: NODE_A.into(),
                    reason: "r<".into(),
                    revoked_at: GoTime::from_unix(1_700_000_000, 123_456_789),
                    expires_at: GoTime::from_unix(1_700_000_600, 100_000_000),
                },
                kicked: 2,
            }),
        ),
        (
            "revoke_jwt_min",
            line(&event(
                GoTime::from_unix_ms(1_700_000_000_000),
                GoTime::ZERO,
            )),
        ),
        (
            "revoke_jwt_edges",
            line(&event(
                GoTime::from_unix(-1, 5),
                GoTime::from_unix(253_402_300_799, 999_999_999),
            )),
        ),
        (
            "revoke_jwt_year_zero",
            line(&event(
                GoTime::from_unix(-62_162_078_400, 0),
                GoTime::default(),
            )),
        ),
        (
            "revoke_jwt_year_10000",
            goencode::encoder_line(&event(GoTime::from_unix(253_402_300_800, 0), GoTime::ZERO)),
        ),
        (
            "revocation_status",
            line(&RevocationStats {
                entries: 1,
                max_entries: 2,
                total_recorded: 3,
                total_evicted: 4,
                total_rejected_full: 5,
                total_kicked: 6,
            }),
        ),
        ("revocation_status_min", line(&RevocationStats::default())),
    ]
}

#[test]
fn replies_as_go() {
    let mut rust = rust_replies();
    let answers = answer_replies();
    let count = answers.len();
    rust.extend(answers);
    assert_eq!(
        rust.len(),
        rust_replies().len() + count,
        "reply names repeat"
    );
    let corpus = corpus();
    assert_eq!(rust.len(), corpus.replies.len());
    for case in corpus.replies {
        let got = rust
            .get(case.name.as_str())
            .unwrap_or_else(|| panic!("no Rust reply named {}", case.name));
        assert_eq!(String::from_utf8_lossy(got), case.line, "{}", case.name);
        assert_eq!(got.as_slice(), case.line.as_bytes(), "{}", case.name);
    }
}

#[test]
fn rust_only_markers() {
    let go = line(&status_full());
    let rust = line(&reply::Status {
        implementation: Some(reply::IMPL_RUST.into()),
        ..status_full()
    });
    let rest = go.strip_prefix(b"{").unwrap();
    assert_eq!(rust, [b"{\"impl\":\"rust\",".as_slice(), rest].concat());
    let compact = line(&reply::CompactStatus {
        implementation: reply::IMPL_RUST.into(),
        version: "1.2.3".into(),
        pid: 99,
        features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
    });
    assert!(
        compact.starts_with(b"{\"impl\":\"rust\",\"version\":\"1.2.3\",\"pid\":99,\"features\":[")
    );
    assert!(compact.len() < 4096);
    let ready = reply::DialReply::Ready {
        node_id: NODE_A.into(),
        noise_pub: key(2),
        path: "p".into(),
    };
    let ready = ready.line(true);
    assert!(
        ready.starts_with(b"{\"impl\":\"rust\",\"nodeId\":"),
        "{}",
        show(&ready)
    );
    assert_eq!(
        reply::registered_line("abc", "goat2", 1, true),
        b"{\"id\":\"abc\",\"impl\":\"rust\",\"name\":\"goat2\",\"port\":1,\"t\":\"registered\"}\n"
    );
    // Every watch.snapshot frame carries the marker first, and is otherwise Go's frame.
    for frame in [snapshot_full(), snapshot::Snapshot::default()] {
        let go = frame.line(false);
        let rust = frame.line(true);
        let rest = go.strip_prefix(b"{").unwrap();
        assert_eq!(rust, [b"{\"impl\":\"rust\",".as_slice(), rest].concat());
    }
    assert_eq!(
        control::IMPL_UNVERIFIED,
        b"{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n"
    );
}

/// The relay entitlement JWT a redeem returns (the Go corpus's protoCtlEntitlement).
const ENTITLEMENT: &str = "entitlement-jwt-secret";

/// account.early_access.redeem never answers with the entitlement JWT: Go's daemon clears it before replying
/// (pen/internal/daemon/account.go:1497-1498), and the Rust reply type has no member for it.
#[test]
fn early_access_reply_never_carries_the_entitlement() {
    let corpus = corpus();
    let go = corpus
        .replies
        .iter()
        .find(|case| case.name == "early_access")
        .expect("early_access reply vector");
    assert!(
        !go.line.contains("entitlement") && !go.line.contains(ENTITLEMENT),
        "{}",
        go.line
    );
    let replies = answer_replies();
    let (_, rust) = replies
        .iter()
        .find(|(name, _)| *name == "early_access")
        .expect("early_access Rust reply");
    assert_eq!(rust.as_slice(), go.line.as_bytes());
    let status = answers::EarlyAccessStatus {
        redeemed: true,
        relay_allowed: true,
        ..Default::default()
    };
    let encoded = String::from_utf8(line(&status)).unwrap();
    let shown = format!("{status:?}");
    for text in [encoded, shown] {
        assert!(
            !text.contains("entitlement") && !text.contains(ENTITLEMENT),
            "{text}"
        );
    }
}

#[test]
fn debug_never_prints_credentials() {
    let line = br#"{"op":"join","rendezvous":"rv-secret","label":"label-secret","token":"tok-secret","key":"key-secret","code":"code-secret","deviceCode":"dc-secret","userCode":"uc-secret","verifyCode":"vc-secret","joinChallenge":"jc-secret","signature":"sig-secret","name":"visible"}"#;
    let request = Request::decode(line).unwrap();
    let shown = format!("{request:?} {:?}", control::classify(line));
    assert!(
        shown.contains("visible") && shown.contains("<redacted>"),
        "{shown}"
    );
    assert!(!shown.contains("-secret"), "{shown}");
    assert_eq!(request.token, "tok-secret");
    assert_eq!(&*request.signature, "sig-secret");
    // A later duplicate member replaces (and wipes) the earlier credential, as Go's last-wins decoding does.
    let request = Request::decode(
        br#"{"op":"join","token":"first-secret","TOKEN":"second-secret","key":null}"#,
    )
    .unwrap();
    assert_eq!(request.token, "second-secret");
    assert!(request.key.is_empty());
    let shown = format!("{request:?}");
    assert!(
        shown.contains("token: <redacted>") && shown.contains(r#"key: """#),
        "{shown}"
    );
    assert!(!shown.contains("-secret"), "{shown}");

    let psk = [0x5a_u8; 32];
    let invite = format!(
        r#"{{"op":"service.invite","id":"{INVITE_ID}","psk":"{}","expiresAt":1700000000000}}"#,
        URL_SAFE_NO_PAD.encode(psk)
    );
    let context = holder::HolderContext {
        goat2: true,
        account_deleting: false,
    };
    let parsed = holder::parse_op(invite.as_bytes(), context).unwrap();
    assert_eq!(psk_bytes(&parsed.op), psk);
    let shown = format!("{parsed:?}");
    assert!(
        shown.contains(INVITE_ID) && shown.contains("<redacted>"),
        "{shown}"
    );
    assert!(
        !shown.contains("90") && !shown.contains(&URL_SAFE_NO_PAD.encode(psk)),
        "{shown}"
    );

    let shown = [
        format!("{:?}", pending_full()),
        format!(
            "{:?}",
            answers::PendingReply {
                pending: Some(vec![pending_full()])
            }
        ),
        format!(
            "{:?}",
            answers::DeniedReply {
                denied: pending_full()
            }
        ),
        format!("{:?}", account_full()),
        format!("{:?}", login_full()),
        format!(
            "{:?}",
            answers::AccountLogoutResult {
                account: account_full(),
                ..Default::default()
            }
        ),
        format!("{:?}", join_full()),
        format!(
            "{:?}",
            answers::AccountRoomKeyResult {
                room_key: "room-secret".into(),
                ..Default::default()
            }
        ),
        format!(
            "{:?}",
            answers::DashboardReply {
                url: "http://x/#t=token-secret".into(),
                ..Default::default()
            }
        ),
        format!(
            "{:?}",
            answers::PhoneAccountAdmitView {
                code: "code-secret".into(),
                ..Default::default()
            }
        ),
        format!(
            "{:?}",
            reply::InviteReply {
                token: "tok-secret".into(),
                command: "sh -s -- tok-secret".into(),
                windows_command: "iwr tok-secret".into(),
                ..Default::default()
            }
        ),
        format!(
            "{:?}",
            reply::CodeJoinRequest {
                code: "123-secret".into(),
                ..Default::default()
            }
        ),
    ];
    for text in shown {
        assert!(text.contains("<redacted>"), "{text}");
        assert!(!text.contains("-secret"), "{text}");
    }
}
