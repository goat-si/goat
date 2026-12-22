//! Red-first unit tests for `parse_pairing_link_json` (`R-17C`).

use super::parse_pairing_link_json;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

const NOW_SEC: i64 = 1_800_000_000;
const TEST_RELAY: &str = "wss://158-180-76-7.sslip.io";

fn build_qr_bytes(
    version: u8,
    expires_at: u32,
    relays: &[&str],
    direct: &[(u8, &[u8], u16)],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(version);
    out.extend_from_slice(&[0x11u8; 16]); // nodeId (16 bytes -> 26 base32 chars)
    out.extend_from_slice(&[0x22u8; 32]); // serverNoisePub
    out.extend_from_slice(&[0x33u8; 32]); // secret
    out.extend_from_slice(&expires_at.to_be_bytes());
    out.push(relays.len() as u8);
    for r in relays {
        out.push(r.len() as u8);
        out.extend_from_slice(r.as_bytes());
    }
    if version == 2 {
        out.push(direct.len() as u8);
        for &(family, ip, port) in direct {
            out.push(family);
            out.extend_from_slice(ip);
            out.extend_from_slice(&port.to_be_bytes());
        }
    }
    out
}

fn parse_ok(raw: &str, opts: Option<Value>) -> Value {
    let json_str = parse_pairing_link_json(raw.into(), opts.map(|v| v.to_string()))
        .unwrap_or_else(|e| panic!("expected Ok for {raw:?}, got {e:?}"));
    serde_json::from_str(&json_str).expect("output must be valid JSON")
}

#[test]
fn decodes_pen_qr_v1_relay_and_v2_tailscale_lan_and_ipv6_ula() {
    let v1_bytes = build_qr_bytes(1, (NOW_SEC + 300) as u32, &[TEST_RELAY], &[]);
    let v1_link = format!("goat2://pair?pen={}", URL_SAFE_NO_PAD.encode(&v1_bytes));
    let v1 = parse_ok(
        &v1_link,
        Some(json!({ "compiledRelays": [TEST_RELAY], "nowUnixSeconds": NOW_SEC })),
    );
    assert_eq!(v1["schemaVersion"], 1);
    assert_eq!(v1["kind"], "pen_qr");
    assert_eq!(v1["scheme"], "goat2");
    assert_eq!(v1["routeKind"], "pen_relay");
    assert_eq!(v1["penQr"]["version"], 1);
    assert_eq!(v1["penQr"]["relays"], json!([TEST_RELAY]));
    assert_eq!(v1["penQr"]["direct"], json!([]));
    assert_eq!(v1["penQr"]["expiresAtUnixSeconds"], NOW_SEC + 300);
    let pub_b64 = v1["penQr"]["serverNoisePubB64"].as_str().unwrap();
    let sec_b64 = v1["penQr"]["secretB64"].as_str().unwrap();
    assert!(!pub_b64.contains('=') && !pub_b64.contains('+') && !pub_b64.contains('/'));
    assert!(!sec_b64.contains('=') && !sec_b64.contains('+') && !sec_b64.contains('/'));

    // v2 with Tailscale IPv4 direct hint
    let v2_ts_bytes = build_qr_bytes(
        2,
        (NOW_SEC + 300) as u32,
        &[TEST_RELAY],
        &[(4, &[100, 64, 1, 9], 47021)],
    );
    let v2_ts_link = format!(
        "goat2-native://pair?pen={}",
        URL_SAFE_NO_PAD.encode(&v2_ts_bytes)
    );
    let v2_ts = parse_ok(
        &v2_ts_link,
        Some(json!({ "compiledRelays": [TEST_RELAY], "nowUnixSeconds": NOW_SEC })),
    );
    assert_eq!(v2_ts["kind"], "pen_qr");
    assert_eq!(v2_ts["scheme"], "goat2-native");
    assert_eq!(v2_ts["routeKind"], "tailscale_direct");
    assert_eq!(v2_ts["penQr"]["version"], 2);
    assert_eq!(v2_ts["penQr"]["direct"], json!(["100.64.1.9:47021"]));

    // v2 direct-only (0 relays + RFC1918 LAN IPv4)
    let v2_lan_bytes = build_qr_bytes(
        2,
        (NOW_SEC + 300) as u32,
        &[],
        &[(4, &[192, 168, 1, 5], 47021)],
    );
    let v2_lan_link = format!(
        "goat2-dev://pair?pen={}",
        URL_SAFE_NO_PAD.encode(&v2_lan_bytes)
    );
    let v2_lan = parse_ok(
        &v2_lan_link,
        Some(json!({ "compiledRelays": [], "nowUnixSeconds": NOW_SEC })),
    );
    assert_eq!(v2_lan["kind"], "pen_qr");
    assert_eq!(v2_lan["routeKind"], "direct_lan");
    assert_eq!(v2_lan["penQr"]["relays"], json!([]));
    assert_eq!(v2_lan["penQr"]["direct"], json!(["192.168.1.5:47021"]));

    // v2 with Tailscale IPv6 ULA (fd7a:115c:a1e0::1)
    let v6_ts: [u8; 16] = [
        0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
    ];
    let v2_v6_bytes = build_qr_bytes(2, (NOW_SEC + 300) as u32, &[], &[(6, &v6_ts, 47021)]);
    let v2_v6_link = format!("goat2://pair?pen={}", URL_SAFE_NO_PAD.encode(&v2_v6_bytes));
    let v2_v6 = parse_ok(&v2_v6_link, Some(json!({ "nowUnixSeconds": NOW_SEC })));
    assert_eq!(v2_v6["routeKind"], "tailscale_direct");
    assert_eq!(
        v2_v6["penQr"]["direct"],
        json!(["[fd7a:115c:a1e0::1]:47021"])
    );
}

#[test]
fn enforces_qr_expiry_skew_empty_allowlist_and_invalid_payloads() {
    let qr_bytes = build_qr_bytes(2, NOW_SEC as u32, &[TEST_RELAY], &[]);
    let link = format!("goat2://pair?pen={}", URL_SAFE_NO_PAD.encode(&qr_bytes));

    // Exactly at +60s skew is still valid
    let edge_ok = parse_ok(
        &link,
        Some(json!({ "compiledRelays": [TEST_RELAY], "nowUnixSeconds": NOW_SEC + 60 })),
    );
    assert_eq!(edge_ok["kind"], "pen_qr");

    // +61s is expired
    let expired = parse_pairing_link_json(
        link.clone(),
        Some(json!({ "compiledRelays": [TEST_RELAY], "nowUnixSeconds": NOW_SEC + 61 }).to_string()),
    )
    .unwrap_err();
    assert_eq!(expired.code(), "ERR_PAIRING_QR_EXPIRED");

    // Empty compiledRelays MUST fail closed when QR names a relay
    let empty_allowlist = parse_pairing_link_json(
        link.clone(),
        Some(json!({ "compiledRelays": [], "nowUnixSeconds": NOW_SEC }).to_string()),
    )
    .unwrap_err();
    assert_eq!(empty_allowlist.code(), "ERR_PAIRING_QR_RELAY_NOT_ALLOWED");
    // Error detail MUST NOT echo relay host or secret bytes
    assert!(!empty_allowlist.message().contains("sslip.io"));

    // Unlisted relay rejected
    let unlisted = parse_pairing_link_json(
        link,
        Some(
            json!({ "compiledRelays": ["wss://other.example"], "nowUnixSeconds": NOW_SEC })
                .to_string(),
        ),
    )
    .unwrap_err();
    assert_eq!(unlisted.code(), "ERR_PAIRING_QR_RELAY_NOT_ALLOWED");

    // Truncated QR attempt (>=110 chars, <88 decoded bytes) rejected fail-closed
    let short_qr_attempt = format!("goat2://pair?pen={}", "A".repeat(114));
    let trunc_err = parse_pairing_link_json(short_qr_attempt, None).unwrap_err();
    assert_eq!(trunc_err.code(), "ERR_PAIRING_QR_INVALID");
}

#[test]
fn parses_token_links_direct_urls_unwrapped_urls_and_manual_codes() {
    // Custom scheme short symbolic Pen token
    let tok = parse_ok("goat2-native://pair?pen=dev_token_1&route=lan", None);
    assert_eq!(tok["kind"], "pen_token_link");
    assert_eq!(tok["scheme"], "goat2-native");
    assert_eq!(tok["token"], "dev_token_1");
    assert_eq!(tok["routeKind"], "direct_lan");

    // Custom scheme token in fragment
    let frag_tok = parse_ok("goat2://pair#token=frag_tok_99", None);
    assert_eq!(frag_tok["kind"], "pen_token_link");
    assert_eq!(frag_tok["token"], "frag_tok_99");

    // Direct Tailscale HTTP with encoded & and literal + preserved in fragment token
    let ts_http = parse_ok("http://100.64.1.9:8787/pair#token=abc%26def+ghi", None);
    assert_eq!(ts_http["kind"], "direct_host_url");
    assert_eq!(ts_http["hostOrigin"], "http://100.64.1.9:8787");
    assert_eq!(ts_http["token"], "abc&def+ghi");
    assert_eq!(ts_http["routeKind"], "tailscale_direct");

    // Direct HTTPS public host
    let https_direct = parse_ok("https://hub.example.com/pair?token=secret-1", None);
    assert_eq!(https_direct["kind"], "direct_host_url");
    assert_eq!(https_direct["hostOrigin"], "https://hub.example.com");
    assert_eq!(https_direct["token"], "secret-1");
    assert_eq!(https_direct["routeKind"], "pen_relay");

    // Depth-1 unwrap via `url=`
    let unwrapped = parse_ok(
        "goat2://pair?url=https%3A%2F%2Fstudio.ts.net%2Fpair%23token%3Dunwrap_tok",
        None,
    );
    assert_eq!(unwrapped["kind"], "direct_host_url");
    assert_eq!(unwrapped["hostOrigin"], "https://studio.ts.net");
    assert_eq!(unwrapped["token"], "unwrap_tok");
    assert_eq!(unwrapped["routeKind"], "tailscale_direct");
    assert_eq!(unwrapped["unwrappedFromScheme"], "goat2");

    // Manual code
    let manual = parse_ok("  ABCD-1234_xy  ", None);
    assert_eq!(manual["kind"], "manual_code");
    assert_eq!(manual["code"], "ABCD-1234_xy");
}

#[test]
fn blocks_smuggling_quishing_public_http_userinfo_controls_and_missing_params() {
    let cases: &[(&str, &str)] = &[
        ("", "ERR_PAIRING_EMPTY"),
        ("   \t  ", "ERR_PAIRING_EMPTY"),
        ("goat2://pair?pen=abc\r\n", "ERR_PAIRING_CONTROL_CHARS"),
        ("goat2://pair?pen=abc%0d%0a", "ERR_PAIRING_CONTROL_CHARS"),
        ("goat2://pair\\evil", "ERR_PAIRING_CONTROL_CHARS"),
        ("goat2-approve:req-123", "ERR_PAIRING_APPROVAL_FORBIDDEN"),
        ("goat2://approve?id=1", "ERR_PAIRING_APPROVAL_FORBIDDEN"),
        ("goat2://mesh-join?code=1", "ERR_PAIRING_APPROVAL_FORBIDDEN"),
        ("goat2://web-login?tok=1", "ERR_PAIRING_APPROVAL_FORBIDDEN"),
        ("javascript:alert(1)", "ERR_PAIRING_UNSUPPORTED_SCHEME"),
        ("file:///etc/passwd", "ERR_PAIRING_UNSUPPORTED_SCHEME"),
        ("data:text/html,hi", "ERR_PAIRING_UNSUPPORTED_SCHEME"),
        ("ftp://example.com/pair", "ERR_PAIRING_UNSUPPORTED_SCHEME"),
        (
            "goat2://pair?url=file:///etc/passwd",
            "ERR_PAIRING_UNSUPPORTED_SCHEME",
        ),
        (
            "goat2://pair?url=javascript:alert(1)",
            "ERR_PAIRING_UNSUPPORTED_SCHEME",
        ),
        (
            "goat2://pair?url=goat2%3A%2F%2Fpair%3Furl%3Dhttps%3A%2F%2Fhub.example.com",
            "ERR_PAIRING_NESTED_REDIRECT",
        ),
        (
            "https://user:pass@example.com#token=abc",
            "ERR_PAIRING_USERINFO_FORBIDDEN",
        ),
        (
            "goat2://user:pass@pair?token=abc",
            "ERR_PAIRING_USERINFO_FORBIDDEN",
        ),
        (
            "http://8.8.8.8/pair#token=abc",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        (
            "http://fd-evil.com/pair#token=abc",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        (
            "http://[::ffff:10.0.0.1]/pair",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        ("goat2://pair", "ERR_PAIRING_MISSING_PARAMS"),
        ("goat2://pair?pen=", "ERR_PAIRING_MISSING_PARAMS"),
        ("goat2://pair?pen=%20%20", "ERR_PAIRING_MISSING_PARAMS"),
        (
            "goat2://pair?pen=not%20a%20payload",
            "ERR_PAIRING_MALFORMED_PEN",
        ),
        (
            "goat2://pair?pen=goat2-approve%3Aabc",
            "ERR_PAIRING_MALFORMED_PEN",
        ),
        ("goat2://unknown?token=abc", "ERR_PAIRING_UNSUPPORTED_ROUTE"),
        ("short", "ERR_PAIRING_INVALID_CODE"),
        ("bad$code!here", "ERR_PAIRING_INVALID_CODE"),
    ];

    for &(input, expected_code) in cases {
        let err = parse_pairing_link_json(input.into(), None)
            .expect_err(&format!("expected error for {input:?}"));
        assert_eq!(
            err.code(),
            expected_code,
            "wrong code for {input:?}: {err:?}"
        );
        // Secret/URL redaction invariant: error detail must never echo secret/host values
        assert!(
            !err.message().contains("user:pass")
                && !err.message().contains("fd-evil")
                && !err.message().contains("alert(1)"),
            "error leaked input for {input:?}: {}",
            err.message()
        );
    }

    // Oversized input (> 4096 bytes) rejected before trimming
    let huge = format!("{}goat2://pair?token=abc", " ".repeat(4100));
    let err = parse_pairing_link_json(huge, None).unwrap_err();
    assert_eq!(err.code(), "ERR_PAIRING_TOO_LONG");

    // Malformed options JSON rejected
    let opt_err = parse_pairing_link_json("ABCD-1234".into(), Some("{bad".into())).unwrap_err();
    assert_eq!(opt_err.code(), "ERR_PEN_INVALID_ARGUMENT");
    let neg_now = parse_pairing_link_json(
        "ABCD-1234".into(),
        Some(json!({ "nowUnixSeconds": -5 }).to_string()),
    )
    .unwrap_err();
    assert_eq!(neg_now.code(), "ERR_PEN_INVALID_ARGUMENT");
}

#[test]
fn cgate_r1_security_and_options_regressions() {
    // P1 #6: bare `@` authority userinfo & empty-label `.ts.net`/`.local` domains rejected
    for &(input, expected_code) in &[
        (
            "https://@example.com/pair",
            "ERR_PAIRING_USERINFO_FORBIDDEN",
        ),
        ("goat2://@pair?token=abc", "ERR_PAIRING_USERINFO_FORBIDDEN"),
        (
            "http://.ts.net/pair",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        ("http://.local/pair", "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN"),
        (
            "http://a..ts.net/pair",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        // P2 #12: non-Tailscale CGNAT/link-local HTTP rejection
        (
            "http://100.128.0.1/pair",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        (
            "http://169.254.169.254/pair",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        (
            "http://[fe80::1]/pair",
            "ERR_PAIRING_CLEARTEXT_HTTP_FORBIDDEN",
        ),
        // Path traversal & encoded backslash
        (
            "https://hub.example.com/../etc/passwd",
            "ERR_PAIRING_MALFORMED_URL",
        ),
        (
            "https://hub.example.com/%2e%2e/secret",
            "ERR_PAIRING_MALFORMED_URL",
        ),
        (
            "https://hub.example.com/..%2fsecret",
            "ERR_PAIRING_MALFORMED_URL",
        ),
        ("goat2://pair?pen=abc%5cdef", "ERR_PAIRING_CONTROL_CHARS"),
        // P2 #9: bare dangerous schemes with spaces after colon
        ("goat2-approve: req-1", "ERR_PAIRING_APPROVAL_FORBIDDEN"),
        ("javascript: alert(1)", "ERR_PAIRING_UNSUPPORTED_SCHEME"),
    ] {
        let err = parse_pairing_link_json(input.into(), None)
            .expect_err(&format!("expected error for {input:?}"));
        assert_eq!(
            err.code(),
            expected_code,
            "wrong code for {input:?}: {err:?}"
        );
    }

    // Valid `.ts.net` and `.local` hosts still pass
    assert_eq!(
        parse_ok("http://studio.ts.net:8787/pair", None)["routeKind"],
        "tailscale_direct"
    );
    assert_eq!(
        parse_ok("http://mac-studio.local:8787/pair", None)["routeKind"],
        "direct_lan"
    );

    // P2 #9: outer fragment token beats query token on `url=` unwrap
    let unwrapped = parse_ok(
        "goat2://pair?url=https%3A%2F%2Fhub.example.com%2Fpair&token=query_tok#token=frag_tok",
        None,
    );
    assert_eq!(unwrapped["token"], "frag_tok");

    // P2 #9: custom acceptedSchemes cannot shadow `http`/`https`/`javascript`/`goat2-approve`
    let shadowed = parse_ok(
        "https://hub.example.com/pair#token=ok",
        Some(
            json!({ "acceptedSchemes": ["https", "http", "goat2-approve", "javascript", "custom-goat"] }),
        ),
    );
    assert_eq!(shadowed["kind"], "direct_host_url");
    let custom_ok = parse_ok(
        "custom-goat://pair?token=custom123",
        Some(json!({ "acceptedSchemes": ["custom-goat"] })),
    );
    assert_eq!(custom_ok["kind"], "pen_token_link");
    assert_eq!(custom_ok["scheme"], "custom-goat");

    // P2 #12 + P3 #14: allowRawQrBase64 + case-insensitive channel option
    let raw_v2 = build_qr_bytes(
        2,
        (NOW_SEC + 300) as u32,
        &[],
        &[(4, &[192, 168, 1, 20], 47021)],
    );
    let raw_b64 = URL_SAFE_NO_PAD.encode(&raw_v2);
    let raw_parsed = parse_ok(
        &raw_b64,
        Some(json!({
            "allowRawQrBase64": true,
            "channel": "DEV",
            "nowUnixSeconds": NOW_SEC
        })),
    );
    assert_eq!(raw_parsed["kind"], "pen_qr");
    assert!(raw_parsed["scheme"].is_null());
    assert_eq!(raw_parsed["routeKind"], "direct_lan");

    // Non-Tailscale IPv6 ULA (`fd12::1`) classified as direct_lan (not tailscale_direct)
    let v6_lan: [u8; 16] = [0xfd, 0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    let v2_v6_lan = build_qr_bytes(2, (NOW_SEC + 300) as u32, &[], &[(6, &v6_lan, 47021)]);
    let v6_parsed = parse_ok(
        &format!("goat2://pair?pen={}", URL_SAFE_NO_PAD.encode(&v2_v6_lan)),
        Some(json!({ "nowUnixSeconds": NOW_SEC })),
    );
    assert_eq!(v6_parsed["routeKind"], "direct_lan");
}

#[test]
fn https_pen_links_on_goat_hosts_decode_the_pen_qr() {
    let opts = || Some(json!({ "compiledRelays": [TEST_RELAY], "nowUnixSeconds": NOW_SEC }));
    let pen = |expires_at: i64| {
        URL_SAFE_NO_PAD.encode(build_qr_bytes(
            2,
            expires_at as u32,
            &[TEST_RELAY],
            &[(4, &[100, 64, 1, 9], 47021)],
        ))
    };
    let live = pen(NOW_SEC + 300);
    let expected = parse_ok(&format!("goat2://pair?pen={live}"), opts());

    for url in [
        "https://goat.si/pair",
        "https://pair.goat.si/pair",
        "https://pair.goat.si/",
        "https://goat2.app/mobile/pair",
        "https://nightly.app.trygoat.ai/pair",
    ] {
        let parsed = parse_ok(&format!("{url}?pen={live}"), opts());
        assert_eq!(parsed["kind"], "pen_qr", "{url}");
        assert_eq!(parsed["scheme"], "https", "{url}");
        assert_eq!(parsed["penQr"], expected["penQr"], "{url}");
        assert_eq!(parsed["routeKind"], "tailscale_direct", "{url}");
        assert!(parsed["targetUrl"].is_null() && parsed["token"].is_null());
    }

    // The same link behind a custom-scheme `url=` redirect; the outer token does not attach to a Pen QR.
    let nested = parse_ok(
        &format!("goat2-dev://pair?token=outer&url=https%3A%2F%2Fgoat.si%2Fpair%3Fpen%3D{live}"),
        opts(),
    );
    assert_eq!(nested["kind"], "pen_qr");
    assert_eq!(nested["unwrappedFromScheme"], "goat2-dev");
    assert!(nested["token"].is_null());

    let expired = pen(NOW_SEC - 61);
    let short = "A".repeat(114);
    for (query, code) in [
        (format!("pen={expired}"), "ERR_PAIRING_QR_EXPIRED"),
        (format!("pen={short}"), "ERR_PAIRING_QR_INVALID"),
        ("pen=dev_token_1".to_owned(), "ERR_PAIRING_QR_INVALID"),
        ("pen=".to_owned(), "ERR_PAIRING_MISSING_PARAMS"),
        ("pen=bad%20pen".to_owned(), "ERR_PAIRING_MALFORMED_PEN"),
        (
            format!("pen={live}&pen={live}"),
            "ERR_PAIRING_MALFORMED_PEN",
        ),
    ] {
        let err = parse_pairing_link_json(
            format!("https://goat.si/pair?{query}"),
            opts().map(|v| v.to_string()),
        )
        .expect_err(code);
        assert_eq!(err.code(), code);
    }

    // Any other host, and any other GOAT path, stays a direct host URL.
    for url in [
        "https://hub.example.com/pair",
        "https://evilpair.goat.si/pair",
        "https://goat2.app/other",
    ] {
        let parsed = parse_ok(&format!("{url}?pen={live}&token=tok-1"), opts());
        assert_eq!(parsed["kind"], "direct_host_url", "{url}");
        assert_eq!(parsed["token"], "tok-1", "{url}");
    }
}
