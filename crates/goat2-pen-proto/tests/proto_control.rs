//! Control-socket conformance against the Go corpus pen/conformance-vectors/host/proto-control.json.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_pen_proto::control::{
    self, Line, Request, bound, codejoin, goencode, gojson, goquote, holder, reply, traffic,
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
    for case in corpus().holder {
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
    let now_ns = 1_000_000_000_000_i128 * 1_000_000;
    assert!(holder::invite_window_ok(1_000_000_000_001, now_ns));
    assert!(holder::invite_window_ok(1_000_000_600_000, now_ns));
    assert!(!holder::invite_window_ok(1_000_000_600_001, now_ns));
    assert!(!holder::invite_window_ok(1_000_000_000_000, now_ns));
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

#[test]
fn replies_as_go() {
    let rust = rust_replies();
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
    assert_eq!(
        control::IMPL_UNVERIFIED,
        b"{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n"
    );
}
