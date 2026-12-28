use goat2_pen_proto::identity::encode_b64url;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_relay::accounting::Meter;
use goat2_pen_relay::serve::server::TlsMode;
use goat2_pen_store::Home;

use super::super::{Io, dispatch};
use super::*;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn parse(a: &[&str]) -> Result<ServeOptions, String> {
    let mut err = Vec::new();
    match parse_serve(&args(a), &mut err) {
        Ok(o) => Ok(o),
        Err(Failure::Bad(e)) => Err(e),
        Err(Failure::Help) => Err("help".into()),
    }
}

/// `relay <args>` through the folder's dispatch; panics if the verb opens the home. Each verb file keeps its own
/// copy, so lanes P3-D and P3-E never share a test file.
fn run_relay(a: &[&str]) -> (i32, String, String) {
    let open = || -> Result<Home, String> { panic!("the verb opened the home") };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = Io {
        channel: ChannelTag::Release,
        open: &open,
        out: &mut out,
        err: &mut err,
    };
    let code = dispatch(&args(a), &mut io);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// relaycmd_test.go TestRelayServeFlagsAreValidatedWithoutACME, with Go's messages.
#[test]
fn p3d_serve_flags_are_validated_without_acme() {
    let modes = "choose exactly one of --autocert <host>, --cert/--key or --plain";
    let caps = "--max-sockets, --max-per-ip, --max-unauth-per-node, --max-active-per-node, --max-pending-per-node, --max-queued-mib and --max-queued-per-source-mib must be at least 1";
    let meter = "--metered-cap-mib must be at least 0, --control-rate-kib and --control-burst-mib at least 1";
    let bad: &[(&[&str], &str)] = &[
        (&["--listen", ":0"], modes),
        (&["--plain", "--cert", "c", "--key", "k"], modes),
        (
            &["--autocert", "1-2-3-4.sslip.io"],
            "--autocert needs --cache <dir> to keep the certificate",
        ),
        (
            &["--autocert", "1.2.3.4", "--cache", "/tmp/x"],
            r#"--autocert wants a DNS name such as 203-0-113-7.sslip.io, not "1.2.3.4""#,
        ),
        (
            &["--autocert", "localhost", "--cache", "/tmp/x"],
            r#"--autocert wants a DNS name such as 203-0-113-7.sslip.io, not "localhost""#,
        ),
        (
            &["--plain", "--cache", "/tmp/x"],
            "--cache is only for --autocert",
        ),
        (&["--cert", "c"], "--cert and --key go together"),
        (
            &["--plain", "--public-origin", "wss://relay.example/x"],
            r#"--public-origin must be ws://host or wss://host[:port] exactly, got "wss://relay.example/x""#,
        ),
        (
            &["--plain", "--public-origin", "wss://Relay.example:443"],
            r#"--public-origin must be ws://host or wss://host[:port] exactly, got "wss://Relay.example:443""#,
        ),
        (
            &["--cert", "c", "--key", "k", "--listen", ":8443"],
            "--cert needs --public-origin wss://<host the certificate names>",
        ),
        (
            &["--plain", "--listen", ":8080"],
            "--plain without --public-origin listens on loopback only (e.g. --listen 127.0.0.1:8080)",
        ),
        (
            &[
                "--autocert",
                "a.sslip.io",
                "--cache",
                "/tmp/x",
                "--public-origin",
                "wss://b.sslip.io",
            ],
            "--autocert a.sslip.io serves wss://a.sslip.io; --public-origin wss://b.sslip.io differs",
        ),
        (
            &[
                "--autocert",
                "a.sslip.io",
                "--cache",
                "/tmp/x",
                "--listen",
                ":8443",
            ],
            "--autocert needs --listen on port 443 (TLS-ALPN-01)",
        ),
        (
            &["--plain", "--listen", "127.0.0.1:0", "--max-sockets", "0"],
            caps,
        ),
        (
            &["--plain", "--listen", "127.0.0.1:0", "--max-per-ip", "-1"],
            caps,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--max-queued-mib",
                "0",
            ],
            caps,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--max-queued-per-source-mib",
                "0",
            ],
            caps,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--max-unauth-per-node",
                "0",
            ],
            caps,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--metered-cap-mib",
                "-1",
            ],
            meter,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--control-rate-kib",
                "0",
            ],
            meter,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--control-burst-mib",
                "0",
            ],
            meter,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--max-active-per-node",
                "0",
            ],
            caps,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--max-pending-per-node",
                "0",
            ],
            caps,
        ),
        (
            &[
                "--plain",
                "--listen",
                "127.0.0.1:0",
                "--meter-state",
                "/tmp/m",
            ],
            "--meter-state keeps metered counts: it needs --metered-cap-mib",
        ),
        (
            &["--plain", "--listen", "127.0.0.1:0", "extra"],
            r#"unexpected argument "extra""#,
        ),
    ];
    for (a, want) in bad {
        assert_eq!(parse(a).err().as_deref(), Some(*want), "{a:?}");
    }
    let good: &[&[&str]] = &[
        &[
            "--autocert",
            "203-0-113-7.sslip.io",
            "--cache",
            "/tmp/pen-acme",
        ],
        &[
            "--cert",
            "c.pem",
            "--key",
            "k.pem",
            "--listen",
            ":8443",
            "--public-origin",
            "wss://relay.example:8443",
        ],
        &[
            "--plain",
            "--listen",
            ":8080",
            "--public-origin",
            "wss://relay.example",
        ],
        &["--plain", "--listen", "127.0.0.1:0"],
        &["--plain", "--listen", "[::1]:0"],
        &["--plain", "--listen", "localhost:0"],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--enable-v2-tunnel",
            "--max-active-per-node",
            "512",
            "--max-pending-per-node",
            "128",
        ],
    ];
    for a in good {
        assert!(parse(a).is_ok(), "{a:?}: {:?}", parse(a).err());
    }
    let o = parse(&["--plain", "--listen", "127.0.0.1:0"]).unwrap();
    assert_eq!(
        o.config.accounting.meter.cap, 0,
        "metering is on by default"
    );
    let o = parse(&[
        "--plain",
        "--listen",
        "127.0.0.1:0",
        "--metered-cap-mib",
        "4768",
        "--control-rate-kib",
        "16",
        "--control-burst-mib",
        "8",
    ])
    .unwrap();
    assert_eq!(
        o.config.accounting.meter,
        Meter {
            cap: 4768 << 20,
            control_rate: (16 << 10) as f64,
            control_burst: (8 << 20) as f64
        }
    );
}

#[test]
fn p3d_flags_fill_the_relay_settings_and_modes() {
    let o = parse(&["--plain", "--listen", "127.0.0.1:0"]).unwrap();
    assert_eq!(o.listen, "127.0.0.1:0");
    assert_eq!(o.tls, TlsMode::Plain);
    assert_eq!(o.mode(), "plain");
    let c = &o.config;
    assert_eq!(
        (
            c.transport.max_sockets,
            c.transport.max_per_ip,
            c.transport.max_unauth_per_node
        ),
        (4096, 1024, 4)
    );
    assert_eq!(
        (c.room.max_active_per_node, c.room.max_pending_per_node),
        (512, 128)
    );
    assert_eq!(
        (c.budget.max_queued, c.budget.max_queued_per_source),
        (192 << 20, 16 << 20)
    );
    assert_eq!(
        c.accounting.meter.control_allowance(),
        (8192.0, (32 << 20) as f64)
    );
    assert!(
        c.policy.require_browser_workspace_claim,
        "fail-closed default"
    );
    assert!(
        !c.tunnel.enable_v2 && !c.policy.require_entitlement && !c.policy.trust_cf_connecting_ip
    );
    assert!(o.entitlement.is_none() && o.admin_listen.is_empty() && o.meter_state.is_none());

    let o = parse(&[
        "--plain",
        "--listen",
        "127.0.0.1:0",
        "--max-sockets=10",
        "--max-per-ip",
        "0x2",
        "--max-unauth-per-node",
        "3",
        "--max-active-per-node",
        "600",
        "--max-pending-per-node",
        "4",
        "--max-queued-mib",
        "8",
        "--max-queued-per-source-mib",
        "2",
        "--enable-v2-tunnel",
        "--require-browser-workspace-claim=false",
        "--ws-ticket-allowed-origins",
        "https://App.Example",
        "--quota-rate-mib",
        "1",
        "--quota-fps",
        "10",
        "--trust-proxy-cidrs",
        "10.0.0.0/8",
        "--trust-cf-connecting-ip",
        "--traffic-nodes",
        "abcdefghijklmnopqrstuvwxyz",
        "--metered-cap-mib",
        "1",
        "--meter-state",
        "/tmp/meter.json",
        "--admin-token",
        " adm ",
        "--admin-stream-token",
        "str",
    ])
    .unwrap();
    let c = &o.config;
    assert_eq!(
        (
            c.transport.max_sockets,
            c.transport.max_per_ip,
            c.transport.max_unauth_per_node
        ),
        (10, 2, 3)
    );
    assert_eq!(
        (c.room.max_active_per_node, c.room.max_pending_per_node),
        (600, 4)
    );
    assert_eq!(
        (c.budget.max_queued, c.budget.max_queued_per_source),
        (8 << 20, 2 << 20)
    );
    assert!(
        c.tunnel.enable_v2
            && !c.policy.require_browser_workspace_claim
            && c.policy.trust_cf_connecting_ip
    );
    assert_eq!(c.policy.ws_ticket_allowed_origins, ["https://app.example"]);
    assert_eq!(c.accounting.quota.bytes_per_sec, (1 << 20) as f64);
    assert_eq!(c.accounting.quota.frames_per_sec, 10.0);
    assert_eq!(c.policy.trust_proxy_cidrs.len(), 1);
    assert!(
        c.accounting
            .traffic_nodes
            .contains("abcdefghijklmnopqrstuvwxyz")
    );
    assert_eq!(
        o.meter_state.as_deref(),
        Some(std::path::Path::new("/tmp/meter.json"))
    );
    assert_eq!(o.admin_listen, "127.0.0.1:9090");
    assert_eq!(
        c.policy.revocation_admin_token.expose(),
        " adm ",
        "Go passes the token untrimmed"
    );
    assert_eq!(c.policy.revocation_stream_token.expose(), "str");

    let o = parse(&["--autocert", "Relay.Example.com", "--cache", "/tmp/acme"]).unwrap();
    assert_eq!(
        o.tls,
        TlsMode::Autocert {
            host: "Relay.Example.com".into(),
            cache_dir: "/tmp/acme".into()
        }
    );
    assert_eq!(o.config.transport.public_origin, "wss://relay.example.com");
    assert_eq!((o.listen.as_str(), o.mode()), (":443", "tls"));
    let o = parse(&[
        "--cert",
        "c.pem",
        "--key",
        "k.pem",
        "--public-origin",
        "wss://relay.example",
    ])
    .unwrap();
    assert_eq!(
        o.tls,
        TlsMode::Files {
            cert: "c.pem".into(),
            key: "k.pem".into()
        }
    );
}

fn key_arg(n: u8) -> String {
    format!("k{n}={}", encode_b64url(&[n; 32]))
}

/// relaycmd_test.go TestEntitlementModeExplicit and the entitlement checks of parseServe.
#[test]
fn p3d_entitlement_flags_need_keys_and_exactly_one_mode() {
    let base = ["--plain", "--listen", "127.0.0.1:0"];
    let with = |extra: &[&str]| {
        let mut a: Vec<&str> = base.to_vec();
        a.extend_from_slice(extra);
        parse(&a)
    };
    let key = key_arg(1);
    let room = "abcdefghijklmnopqrstuvwxyz";
    let both = "choose exactly one of --require-entitlement or --allow-anonymous-uplink";
    let need = "--require-entitlement and --allow-anonymous-uplink need at least one --entitlement-key or --entitlement-keys-file";
    assert_eq!(
        with(&["--entitlement-key", &key]).err().as_deref(),
        Some(both)
    );
    assert_eq!(
        with(&[
            "--entitlement-key",
            &key,
            "--require-entitlement",
            "--allow-anonymous-uplink"
        ])
        .err()
        .as_deref(),
        Some(both)
    );
    assert_eq!(
        with(&[
            "--entitlement-key",
            &key,
            "--entitlement-room",
            room,
            "--allow-anonymous-uplink"
        ])
        .err()
        .as_deref(),
        Some(both)
    );
    assert_eq!(
        with(&["--allow-anonymous-uplink"]).err().as_deref(),
        Some(need)
    );
    assert_eq!(
        with(&["--require-entitlement"]).err().as_deref(),
        Some(need)
    );
    let o = with(&["--entitlement-key", &key, "--require-entitlement"]).unwrap();
    assert!(o.config.policy.require_entitlement);
    let e = o.entitlement.unwrap();
    assert_eq!(e.keys.keys().collect::<Vec<_>>(), ["k1"]);
    assert_eq!(e.key_flags, std::slice::from_ref(&key));
    let o = with(&["--entitlement-key", &key, "--allow-anonymous-uplink"]).unwrap();
    assert!(!o.config.policy.require_entitlement && o.entitlement.is_some());
    // A room implies enforcement.
    let o = with(&["--entitlement-key", &key, "--entitlement-room", room]).unwrap();
    assert!(o.config.policy.require_entitlement);
    assert_eq!(o.entitlement.unwrap().room, room);
    assert_eq!(
        with(&["--entitlement-room", room]).err().as_deref(),
        Some("--entitlement-room needs trusted entitlement keys")
    );
    assert_eq!(
        with(&[
            "--entitlement-key",
            &key,
            "--entitlement-room",
            "Not-A-Node"
        ])
        .err()
        .as_deref(),
        Some("invalid --entitlement-room")
    );
    assert_eq!(
        with(&["--entitlement-issuer", "iss"]).err().as_deref(),
        Some(
            "--entitlement-issuer and --entitlement-audience need at least one --entitlement-key or --entitlement-keys-file"
        )
    );
    assert_eq!(
        with(&["--entitlement-key", "broken"]).err().as_deref(),
        Some(r#"--entitlement-key: want kid=base64url, got "broken""#)
    );
    // A key file is read at parse time and kept for reloads.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys");
    std::fs::write(&file, format!("{}\n", key_arg(2))).unwrap();
    let o = with(&[
        "--entitlement-keys-file",
        file.to_str().unwrap(),
        "--entitlement-key",
        &key,
        "--allow-anonymous-uplink",
        "--entitlement-issuer",
        "iss",
        "--entitlement-audience",
        "aud",
    ])
    .unwrap();
    let e = o.entitlement.unwrap();
    assert_eq!(e.keys.keys().collect::<Vec<_>>(), ["k1", "k2"]);
    assert_eq!(e.keys_file.as_deref(), Some(file.as_path()));
    assert_eq!((e.issuer.as_str(), e.audience.as_str()), ("iss", "aud"));
}

/// relaycmd_security_test.go TestRelayServeAdminListenRefusesNonLoopbackWithoutToken and
/// TestRelayServeWSTicketFlagDefaultsAndOverrides, through the command line.
#[test]
fn p3d_admin_proxy_and_ticket_flags_are_checked_in_order() {
    let base = ["--plain", "--listen", "127.0.0.1:0"];
    let with = |extra: &[&str]| {
        let mut a: Vec<&str> = base.to_vec();
        a.extend_from_slice(extra);
        parse(&a)
    };
    for addr in ["0.0.0.0:9090", "10.0.0.5:9090", "[::]:9090", ":9090"] {
        assert_eq!(
            with(&["--admin-listen", addr]).err().as_deref(),
            Some("--admin-listen on a non-loopback address requires --admin-token")
        );
    }
    let o = with(&[
        "--admin-listen",
        "0.0.0.0:9090",
        "--admin-token",
        "strong-secret",
    ])
    .unwrap();
    assert_eq!(o.admin_listen, "0.0.0.0:9090");
    assert_eq!(
        with(&["--admin-token", "same", "--admin-stream-token", "same"])
            .err()
            .as_deref(),
        Some("--admin-stream-token must differ from --admin-token")
    );
    assert!(with(&["--trust-proxy-cidrs", "not-a-cidr"]).is_err());
    let o = with(&[
        "--trust-proxy-cidrs",
        "173.245.48.0/20",
        "--trust-cf-connecting-ip",
    ])
    .unwrap();
    assert!(o.config.policy.trust_cf_connecting_ip && o.config.policy.trust_proxy_cidrs.len() == 1);
    assert_eq!(
        with(&["--quota-fps", "-1"]).err().as_deref(),
        Some("--quota-fps must be a finite number >= 0")
    );
    assert_eq!(
        with(&["--quota-fps", "NaN"]).err().as_deref(),
        Some("--quota-fps must be a finite number >= 0")
    );
    assert_eq!(
        with(&["--ws-ticket-allowed-origins", "http://evil.example"])
            .err()
            .as_deref(),
        Some(
            r#"--ws-ticket-allowed-origins: insecure non-loopback origin "http://evil.example" (want https://)"#
        )
    );
    // Go checks the traffic nodes before the entitlement keys, and the keys before the caps.
    assert_eq!(
        with(&[
            "--traffic-nodes",
            "x",
            "--entitlement-key",
            "broken",
            "--max-sockets",
            "0"
        ])
        .err()
        .as_deref(),
        Some(
            r#"--traffic-nodes wants full node ids (26 characters of a-z and 2-7, as goat2-pen ls --json shows), not "x""#
        )
    );
    assert_eq!(
        with(&["--entitlement-key", "broken", "--max-sockets", "0"])
            .err()
            .as_deref(),
        Some(r#"--entitlement-key: want kid=base64url, got "broken""#)
    );
}

#[test]
fn p3d_flag_syntax_errors_print_go_usage_and_fail() {
    let (code, out, err) = run_relay(&["serve", "--bogus"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        err.starts_with("flag provided but not defined: -bogus\nUsage of goat2-pen relay serve:\n"),
        "{err}"
    );
    assert!(
        err.ends_with("pen: flag provided but not defined: -bogus\n"),
        "{err}"
    );
    assert!(
        err.contains("  -listen string\n    \taddress to listen on (default \":443\")\n"),
        "{err}"
    );
    assert!(
        err.contains(
            "  -max-sockets int\n    \tmost sockets the relay holds at once (default 4096)\n"
        ),
        "{err}"
    );
    assert!(
        err.contains("  -plain\n    \tserve without TLS (tests, or behind a TLS terminator)\n"),
        "{err}"
    );
    assert!(err.contains("  -quota-fps float\n"), "{err}");
    assert!(err.contains("  -entitlement-key value\n"), "{err}");
    assert!(
        err.contains("(fail-closed default) (default true)\n"),
        "{err}"
    );
    let (code, _, err) = run_relay(&["serve", "--max-sockets", "lots"]);
    assert_eq!(code, 1);
    assert!(
        err.starts_with("invalid value \"lots\" for flag -max-sockets: parse error\n"),
        "{err}"
    );
    let (code, _, err) = run_relay(&["serve", "--plain=maybe"]);
    assert_eq!(code, 1);
    assert!(
        err.starts_with("invalid boolean value \"maybe\" for -plain: parse error\n"),
        "{err}"
    );
    let (code, _, err) = run_relay(&["serve", "--listen"]);
    assert_eq!(code, 1);
    assert!(
        err.starts_with("flag needs an argument: -listen\n"),
        "{err}"
    );
    let (code, out, err) = run_relay(&["serve", "-h"]);
    assert_eq!((code, out.as_str()), (0, ""));
    assert!(
        err.starts_with("Usage of goat2-pen relay serve:\n") && !err.contains("pen: "),
        "{err}"
    );
}

#[test]
fn p3int_valid_command_line_starts_real_relay_and_shuts_down_cleanly() {
    let open = || -> Result<Home, String> { panic!("the verb opened the home") };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = Io {
        channel: ChannelTag::Release,
        open: &open,
        out: &mut out,
        err: &mut err,
    };
    let env = ServeEnv {
        core: relay_core(),
        shutdown: Box::new(|| Box::pin(async {})),
        log: Arc::new(|_| {}),
        traffic_writer: None,
        getenv: Some(Arc::new(|_| String::new())),
    };
    let code = run_with(&args(&["--plain", "--listen", "127.0.0.1:0"]), &mut io, env);
    let out = String::from_utf8(out).unwrap();
    let err = String::from_utf8(err).unwrap();
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        out.starts_with("goat2-pen relay listening on 127.0.0.1:") && out.ends_with(" (plain)\n"),
        "unexpected stdout: {out:?}"
    );
    // A bad command line still fails as Go's does, without opening the home.
    let (code, out, err) = run_relay(&["serve"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "pen: choose exactly one of --autocert <host>, --cert/--key or --plain\n"
    );
}

#[test]
fn webhook_flags_need_a_listener_keys_a_host_and_a_state_file() {
    let key = key_arg(1);
    let base = [
        "--plain",
        "--listen",
        "127.0.0.1:0",
        "--allow-anonymous-uplink",
        "--entitlement-key",
        &key,
    ];
    let with = |extra: &[&str]| {
        let mut a: Vec<&str> = base.to_vec();
        a.extend_from_slice(extra);
        parse(&a)
    };
    assert!(with(&[]).unwrap().config.webhook_ingress.is_none());
    let full = [
        "--webhook-listen",
        "127.0.0.1:0",
        "--webhook-host",
        "Hooks.Example.com",
        "--webhook-state",
        "routes.json",
    ];
    let w = with(&full).unwrap().config.webhook_ingress.unwrap();
    assert_eq!(
        (w.public_host.as_str(), w.store_deadline_ms, w.tls.is_none()),
        ("hooks.example.com", 5000, true)
    );
    let mut public = full;
    public[1] = "0.0.0.0:8443";
    let tls = ["--webhook-cert", "c.pem", "--webhook-key", "k.pem"];
    assert!(with(&[&public[..], &tls[..]].concat()).is_ok());
    for (args, says) in [
        (&full[2..], "need --webhook-listen"),
        (&full[..2], "--webhook-host wants a DNS name"),
        (&full[..4], "--webhook-state"),
        (&public[..], "loopback only"),
        (&[&full[..], &tls[..2]].concat()[..], "go together"),
        (
            &[&full[..], &["--webhook-store-deadline-ms", "1999"]].concat()[..],
            "2000 to 10000",
        ),
        (
            &[&full[..], &["--webhook-store-deadline-ms", "10001"]].concat()[..],
            "2000 to 10000",
        ),
    ] {
        let err = with(args).err().unwrap_or_default();
        assert!(err.contains(says), "{args:?}: {err}");
    }
    // Without keys no account is entitled, so nobody could ever register.
    let open = [&base[..3], &full[..]].concat();
    assert!(parse(&open).err().unwrap().contains("entitlement keys"));
}

#[test]
fn webhooks_for_offline_hosts_are_kept_only_when_asked_and_72_hours_at_most() {
    let key = key_arg(1);
    let base = [
        "--plain",
        "--listen",
        "127.0.0.1:0",
        "--allow-anonymous-uplink",
        "--entitlement-key",
        &key,
        "--webhook-listen",
        "127.0.0.1:0",
        "--webhook-host",
        "hooks.example.com",
        "--webhook-state",
        "routes.json",
    ];
    let with = |extra: &[&str]| {
        let parsed = parse(&[&base[..], extra].concat())?;
        Ok::<_, String>(parsed.config.webhook_ingress.unwrap().offline)
    };
    assert_eq!(with(&[]).unwrap().max_ttl_secs, 0);
    let all = with(&[
        "--webhook-offline-ttl-secs",
        "259200",
        "--webhook-offline-route-items",
        "10",
        "--webhook-offline-route-mib",
        "2",
        "--webhook-offline-items",
        "100",
        "--webhook-offline-mib",
        "64",
        "--webhook-offline-key",
        "offline.key",
        "--webhook-offline-status",
        "202",
    ])
    .unwrap();
    assert_eq!((all.max_ttl_secs, all.accepted_status), (259_200, 202));
    assert_eq!((all.route_items, all.route_bytes), (10, 2 << 20));
    assert_eq!((all.total_items, all.total_bytes), (100, 64 << 20));
    assert_eq!(all.key_file, Some("offline.key".into()));
    for (name, value, says) in [
        ("ttl-secs", "259201", "72 hours"),
        ("ttl-secs", "-1", "72 hours"),
        ("status", "204", "200 or 202"),
        ("route-items", "0", "at least 1"),
        ("route-items", "10001", "no more than the relay's"),
        ("mib", "15", "no more than the relay's"),
        ("mib", "-1", "no more than the relay's"),
    ] {
        let flag = format!("--webhook-offline-{name}");
        let err = with(&[&flag, value]).err().unwrap_or_default();
        assert!(err.contains(says), "{flag} {value}: {err}");
    }
    let alone = parse(&[&base[..6], &["--webhook-offline-ttl-secs", "60"]].concat());
    assert!(alone.err().unwrap().contains("need --webhook-listen"));
}
