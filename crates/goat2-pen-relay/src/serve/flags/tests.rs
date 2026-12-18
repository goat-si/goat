use super::*;

#[test]
fn p3d_loopback_hosts_match_go() {
    for h in [
        "localhost",
        "127.0.0.1",
        "127.9.9.9",
        "::1",
        "::ffff:127.0.0.1",
    ] {
        assert!(loopback_host(h), "{h}");
    }
    for h in [
        "",
        "0.0.0.0",
        "::",
        "10.0.0.1",
        "LOCALHOST",
        "[::1]",
        "example.com",
    ] {
        assert!(!loopback_host(h), "{h}");
    }
}

#[test]
fn p3d_split_host_port_matches_go() {
    let ok = |s: &str| split_host_port(s).unwrap();
    assert_eq!(ok("127.0.0.1:0"), ("127.0.0.1".into(), "0".into()));
    assert_eq!(ok(":443"), (String::new(), "443".into()));
    assert_eq!(ok("[::1]:9090"), ("::1".into(), "9090".into()));
    assert_eq!(ok("[::]:9090"), ("::".into(), "9090".into()));
    assert_eq!(ok("host:"), ("host".into(), String::new()));
    let err = |s: &str| split_host_port(s).unwrap_err();
    assert_eq!(err("1.2.3.4"), "address 1.2.3.4: missing port in address");
    assert_eq!(err("::1:80"), "address ::1:80: too many colons in address");
    assert_eq!(err("[::1"), "address [::1: missing ']' in address");
    assert_eq!(err("[::1]"), "address [::1]: missing port in address");
    assert_eq!(
        err("[::1]x:80"),
        "address [::1]x:80: missing port in address"
    );
    assert_eq!(
        err("[::1]:80:81"),
        "address [::1]:80:81: too many colons in address"
    );
}

#[test]
fn p3d_traffic_nodes_take_full_node_ids_only() {
    // relaycmd_test.go TestTrafficNodesTakeFullNodeIDsOnly.
    let a = "abcdefghijklmnopqrstuvwxyz";
    let b = "234567234567234567234567ab";
    let got = parse_traffic_nodes(&format!("{a}, {b}")).unwrap();
    assert_eq!(got, BTreeSet::from([a.to_owned(), b.to_owned()]));
    assert!(parse_traffic_nodes("").unwrap().is_empty());
    assert!(parse_traffic_nodes(" , ,").unwrap().is_empty());
    for bad in [&a[..8], &a.to_uppercase(), &format!("{a};{b}")] {
        let e = parse_traffic_nodes(bad).unwrap_err();
        assert_eq!(
            e,
            format!(
                "--traffic-nodes wants full node ids (26 characters of a-z and 2-7, as goat2-pen ls --json shows), not \"{bad}\""
            )
        );
    }
    let many: Vec<String> = (0..=MAX_TRAFFIC_NODES)
        .map(|i| {
            let mut id = String::from("aaaaaaaaaaaaaaaaaaaaaa");
            for d in [i / 512, (i / 64) % 8, (i / 8) % 8, i % 8] {
                id.push(char::from(b"abcdefgh"[d]));
            }
            id
        })
        .collect();
    assert_eq!(
        parse_traffic_nodes(&many.join(",")).unwrap_err(),
        "--traffic-nodes lists 257 node ids; at most 256"
    );
}

#[test]
fn p3d_trusted_proxies_parse_and_mask_as_go() {
    let got = parse_trust_proxy_cidrs(" 173.245.48.7/20 ,, 2001:db8::1/32,127.0.0.1/32").unwrap();
    let shown: Vec<String> = got.iter().map(ToString::to_string).collect();
    assert_eq!(shown, ["173.245.48.0/20", "2001:db8::/32", "127.0.0.1/32"]);
    assert!(parse_trust_proxy_cidrs("").unwrap().is_empty());
    for bad in [
        "not-a-cidr",
        "1.2.3.4",
        "1.2.3.4/33",
        "1.2.3.4/-1",
        "1.2.3.4/+8",
        "1.2.3.4/08",
        "fe80::1%eth0/64",
        "::/129",
    ] {
        assert_eq!(
            parse_trust_proxy_cidrs(bad).unwrap_err(),
            format!(
                "--trust-proxy-cidrs: invalid CIDR \"{bad}\" (want e.g. 127.0.0.1/32 or 173.245.48.0/20)"
            ),
            "{bad}"
        );
    }
}

#[test]
fn p3d_ws_ticket_origins_parse_as_go() {
    // relaycmd_security_test.go TestRelayServeWSTicketFlagDefaultsAndOverrides (the parser's part).
    assert!(parse_ws_ticket_allowed_origins("  ").unwrap().is_empty());
    assert_eq!(
        parse_ws_ticket_allowed_origins(
            "https://App.Example.com, HTTPS://app.example.com,http://127.0.0.1:5173,https://x.test:8443,http://localhost"
        )
        .unwrap(),
        [
            "https://app.example.com",
            "http://127.0.0.1:5173",
            "https://x.test:8443",
            "http://localhost"
        ]
    );
    assert_eq!(
        parse_ws_ticket_allowed_origins("https://a.test,,https://b.test").unwrap_err(),
        "--ws-ticket-allowed-origins: empty origin entry"
    );
    for bad in [
        "https://a.test/",
        "https://a.test/path",
        "https://a.test?x=1",
        "https://a.test#f",
        "https://user@a.test",
        "wss://a.test",
        "https://",
        "a.test",
        "https:a.test",
        "https://a.test:port",
        "https://a b.test",
    ] {
        assert_eq!(
            parse_ws_ticket_allowed_origins(bad).unwrap_err(),
            format!(
                "--ws-ticket-allowed-origins: invalid origin \"{bad}\" (want https://host[:port])"
            ),
            "{bad}"
        );
    }
    // Go's url.Parse: non-ASCII hosts, an empty query or fragment, escapes of non-ASCII bytes are fine.
    assert_eq!(
        parse_ws_ticket_allowed_origins(
            "https://Bücher.example,https://example.org?,https://example.net#,https://b%C3%BCcher.test"
        )
        .unwrap(),
        [
            "https://bücher.example",
            "https://example.org",
            "https://example.net",
            "https://bücher.test"
        ]
    );
    // Go 1.26's strict colons and RFC 6874 zones.
    assert_eq!(
        parse_ws_ticket_allowed_origins("https://[fe80::1%25eth0]:8443,https://a:,https://[::1]")
            .unwrap(),
        ["https://[fe80::1%eth0]:8443", "https://a:", "https://[::1]"]
    );
    for bad in [
        "https://a:b:443",
        "https://a:42:",
        "https://[1.2.3.4]",
        "https://[fe80::1%25]",
        "https://[::1]x",
        "https://a[::1]:443",
        "https://[[::1]",
        "https://[::1][::2]",
    ] {
        assert!(parse_ws_ticket_allowed_origins(bad).is_err(), "{bad}");
    }
    for bad in [
        "https://x%zz.test",
        "https://x%41.test",
        "https://a.test?q",
        "https://a.test#f2",
        "https://a\tb",
    ] {
        assert!(parse_ws_ticket_allowed_origins(bad).is_err(), "{bad}");
    }
    assert_eq!(
        parse_ws_ticket_allowed_origins("http://evil.example").unwrap_err(),
        "--ws-ticket-allowed-origins: insecure non-loopback origin \"http://evil.example\" (want https://)"
    );
}

#[test]
fn p3d_quota_flags_set_rates_and_bursts_as_go() {
    assert_eq!(parse_quota_flags(0.0, 0.0, 0.0).unwrap(), Quota::default());
    let q = parse_quota_flags(2.0, 100.0, 0.1).unwrap();
    assert_eq!(q.bytes_per_sec, 2.0 * 1048576.0);
    assert_eq!(q.burst_bytes, 8.0 * 1048576.0);
    assert_eq!((q.frames_per_sec, q.burst_frames), (100.0, 200.0));
    assert_eq!((q.sessions_per_sec, q.burst_sessions), (0.1, 1.0));
    let small = parse_quota_flags(0.1, 0.2, 0.0).unwrap();
    assert_eq!(small.burst_bytes, 1048576.0);
    assert_eq!(small.burst_frames, 1.0);
    for (args, name) in [
        ((-1.0, 0.0, 0.0), "--quota-rate-mib"),
        ((0.0, f64::NAN, 0.0), "--quota-fps"),
        ((0.0, 0.0, f64::INFINITY), "--quota-sessions-per-sec"),
    ] {
        assert_eq!(
            parse_quota_flags(args.0, args.1, args.2).unwrap_err(),
            format!("{name} must be a finite number >= 0")
        );
    }
}

#[test]
fn p3d_admin_listen_refuses_non_loopback_without_token() {
    // relaycmd_security_test.go TestRelayServeAdminListenRefusesNonLoopbackWithoutToken (the validator's part).
    for addr in ["0.0.0.0:9090", "10.0.0.5:9090", "[::]:9090", ":9090"] {
        assert_eq!(
            validate_admin_config(addr, "", "").unwrap_err(),
            "--admin-listen on a non-loopback address requires --admin-token",
            "{addr}"
        );
    }
    assert_eq!(
        validate_admin_config("0.0.0.0:9090", "strong-secret", "").unwrap(),
        "0.0.0.0:9090"
    );
    assert_eq!(
        validate_admin_config("", "t", "").unwrap(),
        DEFAULT_ADMIN_LISTEN
    );
    assert_eq!(
        validate_admin_config("", "", "s").unwrap(),
        DEFAULT_ADMIN_LISTEN
    );
    assert_eq!(validate_admin_config(" ", "", "").unwrap(), "");
    assert_eq!(
        validate_admin_config("", "same", " same ").unwrap_err(),
        "--admin-stream-token must differ from --admin-token"
    );
    assert_eq!(
        validate_admin_config("localhost", "", "").unwrap_err(),
        "--admin-listen: invalid host:port \"localhost\": address localhost: missing port in address"
    );
    assert_eq!(validate_admin_config("[::1]:1", "", "").unwrap(), "[::1]:1");
}

#[test]
fn p3d_room_ids_follow_go_account_ids() {
    for ok in ["a", "A1", "abc-def_g.h:i", &"x".repeat(128)] {
        assert!(valid_room_id(ok), "{ok}");
    }
    for bad in ["", "-a", ".a", "a..b", "a b", "a/b", &"x".repeat(129), "é"] {
        assert!(!valid_room_id(bad), "{bad}");
    }
}
