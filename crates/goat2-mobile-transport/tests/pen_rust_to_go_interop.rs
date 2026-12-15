//! Live cross-language interoperability tests: Rust Pen initiator (`goat2-mobile-transport`)
//! talking to the authoritative Go Pen responder (`pen/internal/interoptest`) over loopback.

use futures_util::{SinkExt, StreamExt};
use goat2_mobile_transport::pen::client::{
    CachedHints, PenClientError, PenDialOptions, WinningPathKind, dial_pen_session,
    dial_pen_session_with_hints, splice_pen_stream, upgrade_inner_websocket,
};
use goat2_mobile_transport::pen::identity::{PenIdentity, decode_b64url};
use goat2_mobile_transport::pen::noise::{NEGOTIATED_REKEY_INTERVAL, PqMode};
use goat2_mobile_transport::pen::pathrace::RelayWinnerCache;
use goat2_mobile_transport::pen::wire::ChannelTag;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message as WsMessage;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn build_go_harness_once() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let pen_dir = repo_root().join("pen");
        let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(&out_dir).expect("create CARGO_TARGET_TMPDIR");
        let bin_path = out_dir.join(format!(
            "pen-interopharness{}",
            std::env::consts::EXE_SUFFIX
        ));
        let status = Command::new("go")
            .current_dir(&pen_dir)
            .args([
                "build",
                "-o",
                bin_path.to_str().expect("utf8 path"),
                "./internal/interoptest",
            ])
            .status()
            .expect("invoke go build for interoptest");
        assert!(status.success(), "go build ./internal/interoptest failed");
        bin_path
    })
    .clone()
}

struct GoResponderGuard {
    child: Child,
    addr: String,
    node_id: String,
    noise_pub: [u8; 32],
}

impl GoResponderGuard {
    fn spawn(channel: &str, pq: &str) -> Self {
        let bin = build_go_harness_once();
        let mut child = Command::new(&bin)
            .args(["-channel", channel, "-pq", pq])
            .env_clear()
            .envs(
                ["PATH", "HOME", "TMPDIR", "GOCACHE", "GOMODCACHE"]
                    .into_iter()
                    .filter_map(|k| std::env::var(k).ok().map(|v| (k, v))),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn Go interopharness");

        let stdout = child.stdout.take().expect("stdout pipe");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let _ = tx.send(line);
            }
        });

        // Bounded readiness wait (10s) before arming any protocol deadline.
        let deadline = Instant::now() + Duration::from_secs(10);
        let ready = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("Go interopharness did not emit READY within 10s");

        let parts: Vec<&str> = ready.split_whitespace().collect();
        assert_eq!(
            parts.len(),
            5,
            "unexpected READY line from Go harness: {ready:?}"
        );
        assert_eq!(parts[0], "READY");
        let addr = parts[1].to_string();
        let node_id = parts[2].to_string();
        let pub_bytes = decode_b64url(parts[3]).expect("decode noise pub");
        let noise_pub: [u8; 32] = pub_bytes.try_into().expect("32-byte noise pub");

        Self {
            child,
            addr,
            node_id,
            noise_pub,
        }
    }

    fn relay_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn slow_relay_url(&self) -> String {
        format!("http://{}/slow", self.addr)
    }
}

impl Drop for GoResponderGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn rust_initiator_talks_to_go_responder_pq_hybrid_ws_text_and_binary() {
    let go = GoResponderGuard::spawn("release", "prefer");
    let client_id = PenIdentity::generate().expect("generate client identity");
    let winners = RelayWinnerCache::new();
    let cancel = Notify::new();
    let canceled = AtomicBool::new(false);

    let opts = PenDialOptions {
        channel: ChannelTag::Release,
        pq_mode: PqMode::Prefer,
        node_id: go.node_id.clone(),
        remote_noise_pub: go.noise_pub,
        relays: vec![go.relay_url()],
        fallback_relays: vec![],
        direct: vec![],
        service: "echo".into(),
        ws_path: "/ws".into(),
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_secs(10),
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
    };

    let (link, session, path_kind) =
        dial_pen_session(&opts, &client_id, &winners, None, &cancel, &canceled)
            .await
            .expect("Rust initiator handshake against Go responder failed");

    assert_eq!(path_kind, WinningPathKind::Relay);
    assert!(session.hybrid, "expected ML-KEM-768 hybrid upgrade");
    assert_eq!(session.rekey_interval, NEGOTIATED_REKEY_INTERVAL);

    let (io, _close_rx) = splice_pen_stream(link, session);
    let mut ws = upgrade_inner_websocket(io, &go.node_id, "/ws")
        .await
        .expect("inner WebSocket upgrade over Go Pen stream failed");

    // 1. UTF-8 text round-trip.
    ws.send(WsMessage::Text("hello-from-rust-pen".into()))
        .await
        .expect("send text");
    match ws.next().await.expect("text reply").expect("ws ok") {
        WsMessage::Text(t) => assert_eq!(t.as_str(), "hello-from-rust-pen"),
        other => panic!("expected text echo, got {other:?}"),
    }

    // 2. Binary / Z1 passthrough round-trip (proves Rust does NOT block binary like Go RecvText).
    ws.send(WsMessage::Text("SEND_Z1:compressed-payload".into()))
        .await
        .expect("send Z1 trigger");
    match ws.next().await.expect("z1 reply").expect("ws ok") {
        WsMessage::Binary(b) => assert_eq!(b.as_ref(), b"Z1compressed-payload"),
        other => panic!("expected binary Z1 frame, got {other:?}"),
    }

    // 3. Client-sent binary frame echoed back intact.
    let bin = vec![0x5a, 0x31, 0x01, 0x02, 0x03, 0xff];
    ws.send(WsMessage::Binary(bin.clone().into()))
        .await
        .expect("send binary");
    match ws.next().await.expect("bin reply").expect("ws ok") {
        WsMessage::Binary(b) => assert_eq!(b.as_ref(), bin.as_slice()),
        other => panic!("expected binary echo, got {other:?}"),
    }

    // 4. Clean close.
    ws.send(WsMessage::Text("CLOSE_CLEAN".into()))
        .await
        .expect("send close trigger");
    match ws.next().await {
        Some(Ok(WsMessage::Close(Some(frame)))) => {
            assert_eq!(u16::from(frame.code), 1000);
        }
        other => panic!("expected clean close 1000, got {other:?}"),
    }
}

#[tokio::test]
async fn rust_initiator_receives_go_explained_refusals() {
    let go = GoResponderGuard::spawn("release", "prefer");
    let client_id = PenIdentity::generate().expect("generate client identity");
    let winners = RelayWinnerCache::new();
    let cancel = Notify::new();
    let canceled = AtomicBool::new(false);

    let cases = [
        ("refuse-unlisted", Some("unlisted")),
        ("refuse-unregistered", Some("unregistered")),
        ("refuse-unknown", Some("policy_block")),
        ("refuse-plain", None),
    ];

    for (service, expected_reason) in cases {
        let opts = PenDialOptions {
            channel: ChannelTag::Release,
            pq_mode: PqMode::Prefer,
            node_id: go.node_id.clone(),
            remote_noise_pub: go.noise_pub,
            relays: vec![go.relay_url()],
            fallback_relays: vec![],
            direct: vec![],
            service: service.into(),
            ws_path: "/ws".into(),
            offer_rekey: true,
            ask_refusal: true,
            timeout: Duration::from_secs(10),
            allow_loopback_direct: false,
            enforce_relay_allowlist: false,
        };
        let err = dial_pen_session(&opts, &client_id, &winners, None, &cancel, &canceled)
            .await
            .err()
            .expect("expected refusal");
        match err {
            PenClientError::Refused {
                authenticated_reason,
                ..
            } => {
                assert_eq!(
                    authenticated_reason.as_deref(),
                    expected_reason,
                    "service={service}"
                );
            }
            other => panic!("service={service}: expected PenClientError::Refused, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn rust_pathrace_direct_beats_slow_go_relay() {
    let go = GoResponderGuard::spawn("release", "prefer");
    let client_id = PenIdentity::generate().expect("generate client identity");
    let winners = RelayWinnerCache::new();
    let cancel = Notify::new();
    let canceled = AtomicBool::new(false);

    let opts = PenDialOptions {
        channel: ChannelTag::Release,
        pq_mode: PqMode::Prefer,
        node_id: go.node_id.clone(),
        remote_noise_pub: go.noise_pub,
        relays: vec![go.slow_relay_url()],
        fallback_relays: vec![],
        direct: vec![go.addr.clone()],
        service: "echo".into(),
        ws_path: "/ws".into(),
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_secs(10),
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
    };

    let (link, session, path_kind) =
        dial_pen_session(&opts, &client_id, &winners, None, &cancel, &canceled)
            .await
            .expect("PathRace direct vs slow relay failed");
    assert_eq!(path_kind, WinningPathKind::Direct);
    assert!(link.is_direct());
    assert!(session.hybrid);
}

#[tokio::test]
async fn rust_dev_channel_isolation_against_go_dev_responder() {
    let go = GoResponderGuard::spawn("dev", "require");
    let client_id = PenIdentity::generate().expect("generate client identity");
    let winners = RelayWinnerCache::new();
    let cancel = Notify::new();
    let canceled = AtomicBool::new(false);

    // Release channel must NOT connect to a Dev responder (different Noise prologue).
    let wrong_channel = PenDialOptions {
        channel: ChannelTag::Release,
        pq_mode: PqMode::Require,
        node_id: go.node_id.clone(),
        remote_noise_pub: go.noise_pub,
        relays: vec![go.relay_url()],
        fallback_relays: vec![],
        direct: vec![],
        service: "echo".into(),
        ws_path: "/ws".into(),
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_secs(10),
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
    };
    assert!(
        dial_pen_session(
            &wrong_channel,
            &client_id,
            &winners,
            None,
            &cancel,
            &canceled
        )
        .await
        .is_err(),
        "release initiator must fail closed against dev responder"
    );

    // Dev channel + PqMode::Require must succeed and echo!
    let dev_opts = PenDialOptions {
        channel: ChannelTag::Dev,
        ..wrong_channel
    };
    let (link, session, _) =
        dial_pen_session(&dev_opts, &client_id, &winners, None, &cancel, &canceled)
            .await
            .expect("dev initiator with PQ Require must connect to Go dev responder");
    assert!(session.hybrid);
    let (io, _) = splice_pen_stream(link, session);
    let mut ws = upgrade_inner_websocket(io, &go.node_id, "/ws")
        .await
        .expect("dev inner ws");
    ws.send(WsMessage::Text("dev-ok".into()))
        .await
        .expect("send");
    match ws.next().await.expect("reply").expect("ws ok") {
        WsMessage::Text(t) => assert_eq!(t.as_str(), "dev-ok"),
        other => panic!("expected dev-ok, got {other:?}"),
    }
}

#[test]
fn compiled_relay_allowlist_and_atomic_binary_grant_invariants() {
    use goat2_mobile_transport::pen::client::{SocketNegotiationState, ZstdGrantMode};
    use goat2_mobile_transport::pen::wire::{allowed_relays, compiled_relays, fallback_relays_for};

    let release_list = compiled_relays(ChannelTag::Release);
    let dev_list = compiled_relays(ChannelTag::Dev);
    assert!(!release_list.is_empty());
    assert!(!dev_list.is_empty());

    // Unlisted relay is stripped; allowlisted relay is kept and triggers compiled fallbacks.
    let offered = vec![
        "https://evil.example.com".to_string(),
        release_list[0].clone(),
    ];
    let allowed = allowed_relays(ChannelTag::Release, &offered);
    assert_eq!(allowed, vec![release_list[0].clone()]);
    let fallbacks = fallback_relays_for(ChannelTag::Release, &[], &allowed);
    assert_eq!(fallbacks.len(), release_list.len() - 1);
    assert!(!fallbacks.contains(&release_list[0]));

    // Relay-free or custom-relay machines get zero compiled fallbacks.
    assert!(fallback_relays_for(ChannelTag::Release, &[], &[]).is_empty());
    assert!(
        fallback_relays_for(
            ChannelTag::Release,
            &[],
            &["https://custom.example.com".to_string()]
        )
        .is_empty()
    );

    // Atomic binary grant: malformed Zstd dict in combined reply MUST NOT partially enable SchemaBinary!
    let mut neg = SocketNegotiationState::default();
    neg.record_zstd_offer("req-atomic".into(), true)
        .expect("record combined offer");
    neg.observe_text_grant(
        r#"{"type":"transport_negotiated","reqId":"req-atomic","granted":["codec.schema_binary/1","flow.credit_window/1","client_ws.zstd/1","dict:0000000000000000"]}"#,
    );
    assert!(
        !neg.schema_binary_granted(),
        "malformed combined grant must not partially commit schema_binary_granted"
    );
    assert_eq!(neg.zstd_mode(), ZstdGrantMode::Off);
}

#[tokio::test]
async fn magicdns_quad100_udp_resolver_enforces_tailnet_only_answers() {
    use goat2_mobile_transport::pen::client::{parse_magicdns_hint, resolve_magicdns_quad100};
    use std::net::{IpAddr, Ipv4Addr};
    use tokio::net::UdpSocket;

    assert_eq!(
        parse_magicdns_hint("mac.tail1234.ts.net:41234"),
        Some(("mac.tail1234.ts.net".into(), 41234))
    );
    assert_eq!(parse_magicdns_hint("evil.example.com:41234"), None);

    // Helper: spawn a minimal mock UDP DNS responder returning fixed IPv4 answers to A queries.
    async fn run_mock_dns(v4_answers: Vec<Ipv4Addr>) -> std::net::SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind mock dns");
        let addr = sock.local_addr().expect("local addr");
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            for _ in 0..2 {
                let Ok((n, peer)) = sock.recv_from(&mut buf).await else {
                    break;
                };
                if n < 12 {
                    continue;
                }
                let qtype = u16::from_be_bytes([buf[n - 4], buf[n - 3]]);
                let mut resp = Vec::new();
                resp.extend_from_slice(&buf[0..2]); // tx id
                resp.extend_from_slice(&0x8180u16.to_be_bytes()); // QR=1, RD=1, RA=1, NOERROR
                resp.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
                let ancount: u16 = if qtype == 1 {
                    v4_answers.len() as u16
                } else {
                    0
                };
                resp.extend_from_slice(&ancount.to_be_bytes());
                resp.extend_from_slice(&0u16.to_be_bytes());
                resp.extend_from_slice(&0u16.to_be_bytes());
                resp.extend_from_slice(&buf[12..n]); // echo question
                if qtype == 1 {
                    for ip in &v4_answers {
                        resp.extend_from_slice(&0xC00Cu16.to_be_bytes()); // pointer to question name
                        resp.extend_from_slice(&1u16.to_be_bytes()); // TYPE A
                        resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
                        resp.extend_from_slice(&60u32.to_be_bytes()); // TTL
                        resp.extend_from_slice(&4u16.to_be_bytes()); // RDLENGTH
                        resp.extend_from_slice(&ip.octets());
                    }
                }
                let _ = sock.send_to(&resp, peer).await;
            }
        });
        addr
    }

    // 1. Pure Tailscale CGNAT answer -> accepted!
    let good_dns = run_mock_dns(vec![Ipv4Addr::new(100, 64, 12, 34)]).await;
    let res = resolve_magicdns_quad100("mac.tail.ts.net", good_dns, Duration::from_secs(2)).await;
    assert_eq!(res, Some(vec![IpAddr::V4(Ipv4Addr::new(100, 64, 12, 34))]));

    // 2. Mixed answer containing Tailscale + RFC 1918 LAN IP -> entire answer rejected!
    let poisoned_dns = run_mock_dns(vec![
        Ipv4Addr::new(100, 64, 12, 34),
        Ipv4Addr::new(192, 168, 1, 9),
    ])
    .await;
    let res2 =
        resolve_magicdns_quad100("mac.tail.ts.net", poisoned_dns, Duration::from_secs(2)).await;
    assert_eq!(res2, None);
}

// A machine whose pairing saved no relays (or none on the allowlist) still reaches the node over
// the relays the node itself told this phone, as Go's DirectAddrCache.DialRelays races them first
// even with nothing saved; the race reports the direct endpoints it tried in Go's bare form.
#[tokio::test]
async fn cached_relays_alone_reach_the_node_and_raced_endpoints_are_bare() {
    let go = GoResponderGuard::spawn("release", "prefer");
    let client_id = PenIdentity::generate().expect("generate client identity");
    let opts = PenDialOptions {
        channel: ChannelTag::Release,
        pq_mode: PqMode::Prefer,
        node_id: go.node_id.clone(),
        remote_noise_pub: go.noise_pub,
        relays: vec![],
        fallback_relays: vec![],
        direct: vec!["10.255.255.1:9".into()],
        service: "echo".into(),
        ws_path: "/ws".into(),
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_secs(10),
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
    };
    let cached = CachedHints {
        direct: vec!["[fd7a:115c:a1e0::1]:9".into()],
        relays: vec![go.relay_url()],
    };
    let (_link, _session, path, raced) = dial_pen_session_with_hints(
        &opts,
        &client_id,
        &RelayWinnerCache::new(),
        &cached,
        &Notify::new(),
        &AtomicBool::new(false),
    )
    .await
    .expect("the node's own relay alone must reach it");
    assert_eq!(path, WinningPathKind::Relay);
    assert_eq!(
        raced,
        vec![
            "10.255.255.1:9".to_string(),
            "[fd7a:115c:a1e0::1]:9".to_string()
        ]
    );
}
