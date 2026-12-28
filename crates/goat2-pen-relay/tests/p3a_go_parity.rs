//! P3-A Go parity: each scenario ran against the Go relay (`goat2-pen relay serve --plain`, recorded in
//! `go_recorded/p3a_go_parity.json`) and runs against the Rust relay with the same settings, and both must answer the same: HTTP statuses, headers
//! and bodies, close codes and reasons, frames, session ids and byte counts. The scenarios are Go's own relay tests
//! (`pen/internal/relayserver/relayserver_test.go`, `part83_internal_test.go`) seen from outside, plus the refusals Go
//! gives with no entitlement verifier, admin token, push service or tunnel.

mod p3a_support;
mod recorded;

use std::future::Future;
use std::sync::Arc;

use goat2_pen_proto::wire;
use goat2_pen_relay::Config;
use goat2_pen_relay::room::RoomConfig;
use goat2_pen_relay::transport::{TransportConfig, Wiring};
use p3a_support::*;
use tokio::io::AsyncWriteExt as _;

use wire::close_code::{CAPS, OFFLINE, RELAY_AUTH, RELAY_PROTOCOL, REPLACED, TIMEOUT};

/// The digest of the test that names this scenario.
fn scenario_code(name: &str) -> String {
    let source = include_str!("p3a_go_parity.rs");
    let named = source.find(&format!("\"{name}\"")).expect("a scenario");
    let test = source[..named].rfind("async fn p3a_").expect("its test");
    let start = source[test..].lines().next().unwrap();
    recorded::code_of(source, start)
}

/// Runs `scenario` on the Rust relay with `config`; its transcript must be the Go relay's, started with `flags`.
async fn both<F, Fut>(name: &str, flags: &[&str], config: Config, scenario: F) -> Vec<String>
where
    F: Fn(Target) -> Fut,
    Fut: Future<Output = Vec<String>>,
{
    let code = scenario_code(name);
    let want = recorded::go_lines("p3a_go_parity", name, flags, &code);
    let rs = start_rust(config, Wiring::default()).await;
    let got = scenario(rs.target.clone()).await;
    assert_eq!(
        got, want,
        "the Rust relay answered differently from the Go relay"
    );
    want
}

fn line(s: impl Into<String>) -> String {
    s.into()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_http_answers_match_go_byte_for_byte() {
    let id = identity().node_id();
    let upper = id.to_uppercase();
    let transcript = both("http answers", &[], Config::default(), |t| {
        let id = id.clone();
        let upper = upper.clone();
        async move {
            let mut out = Vec::new();
            let mut ask = |name: &str, a: Answer| out.push(format!("{name}: {a:?}"));
            ask("healthz", get(&t, "/healthz", &[]).await);
            ask("upper id", get(&t, &format!("/v1/node/{upper}"), &[]).await);
            ask("long client id", get(&t, &format!("/v1/client/{id}1"), &[]).await);
            ask("node no upgrade", get(&t, &format!("/v1/node/{id}"), &[]).await);
            ask("client no upgrade", get(&t, &format!("/v1/client/{id}"), &[]).await);
            ask("v2 node", get(&t, &format!("/v2/node/{id}"), &[]).await);
            ask("tunnel off", get(&t, &format!("/v2/tunnel/{id}"), &UPGRADE).await);
            ask("ws ticket", get(&t, "/v2/ws-ticket", &[]).await);
            ask("push", get(&t, "/v1/push/register", &[]).await);
            ask("account room", get(&t, "/v1/account-room/acct-1", &UPGRADE).await);
            ask("bad account room", get(&t, "/v1/account-room/-x", &[]).await);
            for p in ["/revocations/push", "/revocations/stream", "/owner-slot", "/owner-slot/claim", "/owner-slot/transfer", "/entitlement/observe"] {
                ask(p, get(&t, p, &[]).await);
            }
            ask("escaped slash", get(&t, "/v1/node/a%2Fb", &[]).await);
            ask("bad escape", get(&t, "/v1/node/%zz", &[]).await);
            ask("upgrade", get(&t, &format!("/v1/node/{id}"), &UPGRADE).await);
            ask(
                "no connection upgrade",
                get(&t, &format!("/v1/client/{id}"), &["Upgrade: websocket", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ=="]).await,
            );
            ask(
                "version 12",
                get(&t, &format!("/v1/node/{id}"), &["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 12", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ=="]).await,
            );
            ask(
                "no key",
                get(&t, &format!("/v1/node/{id}"), &["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13"]).await,
            );
            ask(
                "short key",
                get(&t, &format!("/v1/node/{id}"), &["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: c2hvcnQ="]).await,
            );
            // Go's base64 decoding accepts nonzero unused trailing bits: "R" where "Q" ends the RFC example key.
            ask(
                "key with trailing bits",
                get(&t, &format!("/v1/node/{id}"), &["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZR=="]).await,
            );
            ask(
                "post",
                raw_http(&t, &format!("POST /v1/node/{id} HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n{}", t.addr(), UPGRADE.join("\r\n"))).await,
            );
            ask(
                "http/1.0",
                raw_http(&t, &format!("GET /v1/node/{id} HTTP/1.0\r\nHost: {}\r\n{}", t.addr(), UPGRADE.join("\r\n"))).await,
            );
            let mut bearer = UPGRADE.to_vec();
            bearer.push("Authorization: Bearer abc");
            ask("uplink with a token", get(&t, &format!("/v1/node/{id}"), &bearer).await);
            out
        }
    })
    .await;
    // The answers the scenario exists for.
    let has = |prefix: &str, needle: &str| {
        transcript
            .iter()
            .any(|l| l.starts_with(prefix) && l.contains(needle))
    };
    assert!(has(
        "healthz:",
        r#"{\"ok\":true,\"version\":\"pen-relay/1.0\"}"#
    ));
    assert!(has("upper id:", "status: 400"));
    assert!(has("node no upgrade:", "status: 426"));
    assert!(has("v2 node:", "status: 404"));
    assert!(has("upgrade:", "status: 101"));
    assert!(has(
        "account room:",
        "relay entitlement verifier not configured"
    ));
    assert!(has("version 12:", "unsupported WebSocket protocol version"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_sessions_carry_data_both_ways_and_close_codes() {
    // relayserver_test.go:267-291.
    let t = both("sessions", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        let mut n = ready(&t, NodeOpts::default()).await;
        let mut first = open(&t, &mut n, true).await;
        let mut second = open(&t, &mut n, true).await;
        out.push(format!("sids {} {}", first.sid, second.sid));
        first.c.send(b"hello").await;
        let f = n.expect(wire::FRAME_DATA, first.sid).await;
        out.push(format!("node got {:?}", String::from_utf8_lossy(&f.2)));
        n.frame_out(wire::FRAME_DATA, second.sid, b"world").await;
        out.push(format!(
            "client got {:?}",
            String::from_utf8_lossy(&second.c.msg().await)
        ));
        first.c.close(Some(4000)).await;
        out.push(format!(
            "CLOSE {}",
            u16::from_le_bytes(
                n.expect(wire::FRAME_CLOSE, first.sid).await.2[..2]
                    .try_into()
                    .unwrap()
            )
        ));
        out.push(format!("first ended {:?}", first.c.ended().await));
        n.frame_out(wire::FRAME_CLOSE, second.sid, &[0x01, 0x10])
            .await;
        out.push(format!("second ended {:?}", second.c.ended().await));
        out
    })
    .await;
    assert_eq!(t[0], "sids 1 2");
    assert!(t.contains(&line("CLOSE 4000")));
    assert!(
        t.iter()
            .any(|l| l.starts_with("second ended") && l.contains("4097"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_bad_answers_close_4403_and_offline_clients_4404() {
    // relayserver_test.go:293-328, 691-698.
    let t = both("bad answers", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        let other = identity().node_id();
        let flip: fn(Vec<u8>) -> Vec<u8> = |mut a| {
            a[32] ^= 1;
            a
        };
        let short: fn(Vec<u8>) -> Vec<u8> = |mut a| {
            a.truncate(95);
            a
        };
        let cases = [
            NodeOpts {
                answer: Some(flip),
                ..NodeOpts::default()
            },
            NodeOpts {
                path: Some(other),
                ..NodeOpts::default()
            },
            NodeOpts {
                answer: Some(short),
                ..NodeOpts::default()
            },
        ];
        for o in cases {
            let mut n = node(&t, o).await;
            out.push(format!("bad answer {:?}", n.ended().await));
        }
        let mut long = node(
            &t,
            NodeOpts {
                silent: true,
                ..NodeOpts::default()
            },
        )
        .await;
        long.send(&vec![0; (1 << 20) + 1]).await;
        out.push(format!("long answer {:?}", long.ended().await));
        let mut c = client(&t, &identity().node_id(), true).await;
        c.send_text("hello").await;
        out.push(format!("offline {:?}", c.ended().await));
        out
    })
    .await;
    for l in &t[..4] {
        assert!(l.contains(&format!("code: {RELAY_AUTH}")), "{l}");
    }
    assert!(t[4].contains(&format!("code: {OFFLINE}")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_a_newer_uplink_replaces_4409_and_never_reuses_a_sid() {
    // relayserver_test.go:330-348.
    let t = both("newer uplink", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        let id = identity();
        let mut old = ready_with(&t, Arc::clone(&id), NodeOpts::default()).await;
        let mut s = active(&t, &mut old, true).await;
        let mut replacement = node_with(&t, Arc::clone(&id), NodeOpts::default()).await;
        out.push(format!("old {:?}", old.ended().await));
        out.push(format!("session {:?}", s.c.ended().await));
        replacement.wait_online().await;
        let next = open(&t, &mut replacement, true).await;
        out.push(format!("sids {} then {}", s.sid, next.sid));
        out
    })
    .await;
    assert!(t[0].contains(&format!("code: {REPLACED}")));
    assert!(t[1].contains(&format!("code: {OFFLINE}")));
    assert_eq!(t[2], "sids 1 then 2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_pending_and_active_caps_end_sessions_4429() {
    // relayserver_test.go:350-396, with small caps so both relays take the same few sessions.
    let config = Config {
        room: RoomConfig {
            max_active_per_node: 4,
            max_pending_per_node: 8,
        },
        ..Config::default()
    };
    let t = both(
        "caps",
        &["--max-active-per-node", "4", "--max-pending-per-node", "8"],
        config,
        |t| async move {
            let mut out = Vec::new();
            let mut n = ready(&t, NodeOpts::default()).await;
            let mut pending = Vec::new();
            for _ in 0..8 {
                pending.push(open(&t, &mut n, true).await);
            }
            let _ninth = client(&t, &n.node_id, true).await;
            out.push(format!("CLOSE {}", n.close_of(pending[0].sid).await));
            out.push(format!("open {:?}", n.expect(wire::FRAME_OPEN, 0).await.1));
            out.push(format!("oldest {:?}", pending[0].c.ended().await));
            // Answer four; the fifth answer passes the active cap.
            for s in pending.iter_mut().skip(1).take(4) {
                n.frame_out(wire::FRAME_DATA, s.sid, b"hi").await;
                out.push(format!(
                    "answered {}",
                    String::from_utf8_lossy(&s.c.msg().await)
                ));
            }
            let extra = &mut pending[5];
            n.frame_out(wire::FRAME_DATA, extra.sid, b"one too many")
                .await;
            out.push(format!("extra CLOSE {}", n.close_of(extra.sid).await));
            out.push(format!("extra {:?}", extra.c.ended().await));
            out
        },
    )
    .await;
    assert_eq!(t[0], format!("CLOSE {CAPS}"));
    assert_eq!(t[t.len() - 2], format!("extra CLOSE {CAPS}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_bad_frames_and_acks_close_4402() {
    // relayserver_test.go:442-489.
    let t = both("bad frames", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        for typ in [wire::FRAME_OPEN, 4, 5, 6, 7, 9] {
            let mut n = ready(&t, NodeOpts::default()).await;
            let mut s = open(&t, &mut n, true).await;
            n.frame_out(typ, s.sid, &[]).await;
            out.push(format!(
                "type {typ}: uplink {:?} session {:?}",
                n.ended().await,
                s.c.ended().await
            ));
        }
        let mut junk = ready(&t, NodeOpts::default()).await;
        junk.send(&[2, 0, 0]).await;
        out.push(format!("short {:?}", junk.ended().await));
        for (name, acks) in [
            ("non-decimal", vec!["a:1x"]),
            ("leading zero", vec!["a:01"]),
            ("over", vec!["over"]),
            ("decreasing", vec!["at", "below"]),
        ] {
            let mut n = ready(
                &t,
                NodeOpts {
                    no_ack: true,
                    ..NodeOpts::default()
                },
            )
            .await;
            let got = n.received.load(std::sync::atomic::Ordering::SeqCst);
            for a in acks {
                let text = match a {
                    "over" => wire::format_ack(got + 1),
                    "at" => wire::format_ack(got),
                    "below" => wire::format_ack(got - 1),
                    other => other.to_owned(),
                };
                n.send_text(&text).await;
            }
            out.push(format!("{name}: {:?}", n.ended().await));
        }
        let mut n = ready(&t, NodeOpts::default()).await;
        let mut s = open(&t, &mut n, true).await;
        s.c.send_text("a:1").await;
        out.push(format!(
            "client ack {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        // A text that is not UTF-8 is still a text: 1003, or 4402 when it starts as an ACK.
        let mut s = open(&t, &mut n, true).await;
        s.c.send_raw_text(&[0xff, 0xfe]).await;
        out.push(format!(
            "binary text {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        let mut s = open(&t, &mut n, true).await;
        s.c.send_raw_text(b"a:\xff").await;
        out.push(format!(
            "binary ack {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        out
    })
    .await;
    for l in &t[..7] {
        assert!(
            l.matches(&format!("code: {RELAY_PROTOCOL}")).count() >= 1,
            "{l}"
        );
    }
    assert!(
        t.iter()
            .any(|l| l.starts_with("binary text") && l.contains("code: 1003"))
    );
    assert!(
        t.iter()
            .any(|l| l.starts_with("binary ack") && l.contains(&format!("code: {RELAY_PROTOCOL}")))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_windows_and_message_limits() {
    // relayserver_test.go:418-440, 491-526, 528-555.
    let t = both("windows", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        let mut n = ready(&t, NodeOpts::default()).await;
        // Exactly 4 MiB reaches a client that never ACKs, then its session ends 4408.
        let mut s = open(&t, &mut n, false).await;
        let chunk = vec![0u8; 64 << 10];
        for _ in 0..(4 << 20) / chunk.len() + 1 {
            n.frame_out(wire::FRAME_DATA, s.sid, &chunk).await;
        }
        out.push(format!("silent CLOSE {}", n.close_of(s.sid).await));
        out.push(format!("silent {:?}", s.c.ended().await));
        out.push(format!(
            "silent got {}",
            s.c.received.load(std::sync::atomic::Ordering::SeqCst)
        ));
        // 1 MiB is forwarded; one byte more closes 1009.
        let mut s = active(&t, &mut n, true).await;
        s.c.send(&vec![0; 1 << 20]).await;
        out.push(format!(
            "forwarded {}",
            n.expect(wire::FRAME_DATA, s.sid).await.2.len()
        ));
        s.c.send(&vec![0; (1 << 20) + 1]).await;
        out.push(format!(
            "too big {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        // ping gets pong on both sides; other text closes 1003.
        let mut s = open(&t, &mut n, true).await;
        n.send_text("ping").await;
        s.c.send_text("ping").await;
        out.push(format!("pongs {} {}", n.text().await, s.c.text().await));
        s.c.send_text("hello").await;
        out.push(format!(
            "text {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        // A pending session may send one first message of at most 4096 bytes.
        let mut s = open(&t, &mut n, true).await;
        s.c.send(b"one").await;
        out.push(format!(
            "first {:?}",
            n.expect(wire::FRAME_DATA, s.sid).await.2
        ));
        s.c.send(b"two").await;
        out.push(format!(
            "second before answer {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        let mut s = open(&t, &mut n, true).await;
        s.c.send(&vec![1; 4097]).await;
        out.push(format!(
            "long first {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        // A low-order Noise ephemeral ends its session 1008 before it is forwarded (part83_internal_test.go:24-40).
        let mut s = open(&t, &mut n, true).await;
        let mut ik = vec![0x01];
        ik.extend_from_slice(&[0; 32]);
        s.c.send(&ik).await;
        out.push(format!(
            "low order {:?} CLOSE {}",
            s.c.ended().await,
            n.close_of(s.sid).await
        ));
        // A close without a status reaches the node as 1005 and comes back to the client.
        let mut s = open(&t, &mut n, true).await;
        s.c.close(None).await;
        out.push(format!(
            "no status CLOSE {} {:?}",
            n.close_of(s.sid).await,
            s.c.ended().await
        ));
        n.send_text("hello").await;
        out.push(format!("uplink text {:?}", n.ended().await));
        out
    })
    .await;
    assert_eq!(t[0], format!("silent CLOSE {TIMEOUT}"));
    assert_eq!(t[2], format!("silent got {}", 4 << 20));
    assert_eq!(t[3], format!("forwarded {}", 1 << 20));
    assert!(t[4].contains("code: 1009"));
    assert_eq!(t[5], "pongs pong pong");
    assert!(
        t.iter()
            .any(|l| l.starts_with("low order") && l.contains("code: 1008"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_a_heavy_session_ends_4408_while_a_light_one_flows() {
    // relayserver_test.go:418-440 and 700-719.
    let t = both("heavy session", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        let mut n = ready(
            &t,
            NodeOpts {
                no_ack: true,
                ..NodeOpts::default()
            },
        )
        .await;
        let mut heavy = active(&t, &mut n, true).await;
        let light = active(&t, &mut n, true).await;
        let chunk = vec![0u8; 64 << 10];
        for _ in 0..70 {
            heavy.c.send(&chunk).await;
        }
        out.push(format!("heavy CLOSE {}", n.close_of(heavy.sid).await));
        out.push(format!("heavy {:?}", heavy.c.ended().await));
        let got = n.received.load(std::sync::atomic::Ordering::SeqCst);
        // How much the uplink takes before the heavy session ends depends on how fast the writer drains, in both
        // relays; the bound is the contract (relayserver_test.go:434-436).
        out.push(format!(
            "uplink got at most 4 MiB - 16 KiB + 7: {}",
            got <= (4 << 20) - (16 << 10) + 7
        ));
        light.c.send(b"still here").await;
        out.push(format!(
            "light {:?}",
            String::from_utf8_lossy(&n.expect(wire::FRAME_DATA, light.sid).await.2)
        ));
        out
    })
    .await;
    assert_eq!(t[0], format!("heavy CLOSE {TIMEOUT}"));
    assert_eq!(t[2], "uplink got at most 4 MiB - 16 KiB + 7: true");
    assert!(t[3].contains("still here"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_malformed_websocket_frames_end_the_socket_as_go_does() {
    // Every frame rule coder/websocket enforces on a server socket, each on a fresh unauthenticated uplink: what comes
    // back (the 1002 close and its reason, a dropped connection, or the echo of a close) must be Go's.
    fn masked(b0: u8, payload: &[u8]) -> Vec<u8> {
        let key = [1u8, 2, 3, 4];
        let mut f = vec![b0];
        if payload.len() < 126 {
            f.push(0x80 | payload.len() as u8);
        } else {
            f.push(0x80 | 126);
            f.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        f.extend_from_slice(&key);
        f.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
        f
    }
    let mut close_1014 = 1014u16.to_be_bytes().to_vec();
    close_1014.extend_from_slice(b"bye");
    let mut close_4000 = 4000u16.to_be_bytes().to_vec();
    close_4000.push(0xff);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("rsv1", masked(0x80 | 0x40 | 0x2, &[0])),
        ("rsv3 on a ping", masked(0x80 | 0x10 | 0x9, &[])),
        ("unmasked", vec![0x80 | 0x2, 1, 0]),
        ("unknown opcode", masked(0x80 | 0x3, &[])),
        ("unknown control opcode", masked(0x80 | 0xb, &[])),
        ("long ping", masked(0x80 | 0x9, &[0; 126])),
        ("fragmented ping", masked(0x9, &[])),
        ("one byte close", masked(0x80 | 0x8, &[3])),
        ("close 999", masked(0x80 | 0x8, &999u16.to_be_bytes())),
        ("close 1005", masked(0x80 | 0x8, &1005u16.to_be_bytes())),
        ("close 1014", masked(0x80 | 0x8, &close_1014)),
        ("close without status", masked(0x80 | 0x8, &[])),
        (
            "close with a reason that is not UTF-8",
            masked(0x80 | 0x8, &close_4000),
        ),
        ("stray continuation", masked(0x80, &[0])),
        (
            "new message mid-message",
            [masked(0x2, &[0]), masked(0x80 | 0x2, &[0])].concat(),
        ),
        // A ping and a close in one packet: the pong goes out before the close is echoed.
        (
            "ping then close",
            [
                masked(0x80 | 0x9, b"p"),
                masked(0x80 | 0x8, &1000u16.to_be_bytes()),
            ]
            .concat(),
        ),
    ];
    let cases = Arc::new(cases);
    let t = both("malformed frames", &[], Config::default(), |t| {
        let cases = Arc::clone(&cases);
        async move {
            let mut out = Vec::new();
            for (name, frame) in cases.iter() {
                let mut s = raw_upgrade(&t, &format!("/v1/node/{}", identity().node_id())).await;
                let challenge = read_server_frame(&mut s).await;
                out.push(format!(
                    "{name}: challenge {:?}",
                    challenge.map(|(op, p)| (op, p.len()))
                ));
                s.write_all(frame).await.unwrap();
                let mut seen = Vec::new();
                while let Some((op, p)) = read_server_frame(&mut s).await {
                    seen.push((op, String::from_utf8_lossy(&p).into_owned(), p));
                    if seen.last().is_some_and(|(op, _, _)| *op == 8) {
                        break;
                    }
                }
                out.push(format!("{name}: then {seen:?}"));
            }
            out
        }
    })
    .await;
    let then = |name: &str| {
        t.iter()
            .find(|l| l.starts_with(&format!("{name}: then")))
            .unwrap()
            .clone()
    };
    assert!(
        then("rsv1").contains("received header with unexpected rsv bits set: true:false:false")
    );
    assert!(then("long ping").contains("received control frame payload with invalid length: 126"));
    assert!(then("close 1014").contains("bye"), "a 1014 close is echoed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_an_empty_frame_flood_ends_only_its_own_session() {
    // relayserver_test.go:700-719: once the node stops reading, an answered session's empty DATA frames pile up toward
    // it, and only that session ends (its fair share of the uplink's queue), never the uplink.
    let t = both(
        "empty frame flood",
        &[],
        Config::default(),
        |t| async move {
            let mut n = ready(&t, NodeOpts::default()).await;
            let mut s = active(&t, &mut n, true).await;
            n.pause_reading();
            let mut sent = 0u64;
            while !s.c.has_ended() && sent < 2_000_000 {
                s.c.send(&[]).await;
                sent += 1;
            }
            let end = s.c.ended().await;
            n.resume_reading();
            // The empty frames that reached the node before the session's CLOSE.
            let mut delivered = 0u64;
            let close = loop {
                let (typ, sid, p) = n.frame().await;
                assert_eq!(sid, s.sid, "only the flooding session has frames");
                if typ == wire::FRAME_CLOSE {
                    break u16::from_le_bytes([p[0], p[1]]);
                }
                assert!(typ == wire::FRAME_DATA && p.is_empty(), "frame {typ}");
                delivered += 1;
            };
            // Still online: the uplink answers a ping, and a new client gets its OPEN through.
            n.wait_online().await;
            let _again = client(&t, &n.node_id, true).await;
            let open = n.frame().await.0;
            vec![
                format!("flood {end:?}"),
                format!("CLOSE {close}"),
                format!("then OPEN {}", open == wire::FRAME_OPEN),
                format!(
                    "several empty frames passed: {}",
                    delivered > 1 && delivered < sent
                ),
            ]
        },
    )
    .await;
    assert!(t[0].contains(&format!("code: {TIMEOUT}")));
    assert_eq!(t[1], format!("CLOSE {TIMEOUT}"));
    assert_eq!(t[2], "then OPEN true");
    assert_eq!(t[3], "several empty frames passed: true");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_listener_caps_close_at_accept_and_the_real_node_evicts_a_squatter() {
    // relayserver_test.go:641-672.
    for (flag, config) in [
        (
            "--max-sockets",
            Config {
                transport: TransportConfig {
                    max_sockets: 2,
                    ..TransportConfig::default()
                },
                ..Config::default()
            },
        ),
        (
            "--max-per-ip",
            Config {
                transport: TransportConfig {
                    max_per_ip: 2,
                    ..TransportConfig::default()
                },
                ..Config::default()
            },
        ),
    ] {
        let t = both(flag, &[flag, "2"], config, |t| async move {
            let _a = node(
                &t,
                NodeOpts {
                    silent: true,
                    ..NodeOpts::default()
                },
            )
            .await;
            let _b = node(
                &t,
                NodeOpts {
                    silent: true,
                    ..NodeOpts::default()
                },
            )
            .await;
            let status = dial_status(&t, &format!("/v1/node/{}", identity().node_id()), &[]).await;
            vec![format!("third {status}")]
        })
        .await;
        assert_eq!(
            t,
            ["third 0"],
            "the listener closes a connection past its caps at accept"
        );
    }
    let t = both("squatter", &[], Config::default(), |t| async move {
        let id = identity();
        let mut squatters = Vec::new();
        for _ in 0..4 {
            squatters.push(
                node_with(
                    &t,
                    Arc::clone(&id),
                    NodeOpts {
                        silent: true,
                        ..NodeOpts::default()
                    },
                )
                .await,
            );
        }
        let mut real = node_with(&t, Arc::clone(&id), NodeOpts::default()).await;
        real.wait_online().await;
        vec![format!("oldest squatter {:?}", squatters[0].ended().await)]
    })
    .await;
    assert!(t[0].contains(&format!("code: {CAPS}")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_clients_are_refused_as_go_refuses_them_without_a_verifier() {
    let t = both("no verifier", &[], Config::default(), |t| async move {
        let mut out = Vec::new();
        let n = ready(&t, NodeOpts::default()).await;
        let mut q = WsPeer::dial(&t, &format!("/v1/client/{}?token=x", n.node_id), &[])
            .await
            .0;
        out.push(format!("query token {:?}", q.ended().await));
        let mut b = client_with(&t, &n.node_id, true, &[("authorization", "Bearer abc")]).await;
        out.push(format!("bearer {:?}", b.ended().await));
        let mut c = WsPeer::dial(
            &t,
            &format!("/v1/client/{}?channel=control", n.node_id),
            &[],
        )
        .await
        .0;
        c.send_text("ping").await;
        out.push(format!("control channel {}", c.text().await));
        out
    })
    .await;
    assert_eq!(
        t[0],
        r#"query token Ended { code: 4403, reason: "query auth forbidden" }"#
    );
    assert_eq!(
        t[1],
        r#"bearer Ended { code: 4401, reason: "relay entitlement verifier not configured" }"#
    );
}
