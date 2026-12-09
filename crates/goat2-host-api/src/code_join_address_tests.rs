//! code_join_address: the host's own check of `code_join_start.address` before anything reaches Pen.

use std::net::IpAddr;

use serde_json::json;

use super::*;

fn ok(raw: &str) -> CodeJoinTarget {
    parse_code_join_address(raw).unwrap_or_else(|e| panic!("{raw:?} refused: {}", e.code()))
}

fn refused(raw: &str) -> CodeJoinRefusal {
    match parse_code_join_address(raw) {
        Ok(t) => panic!("{raw:?} accepted as {t:?}"),
        Err(e) => e,
    }
}

#[test]
fn magicdns_names_with_a_port_are_taken_in_canonical_form() {
    for (raw, name, port) in [
        (
            "studio.tail1234.ts.net:47021",
            "studio.tail1234.ts.net",
            47021,
        ),
        (
            "Studio.Tail1234.TS.NET:47022",
            "studio.tail1234.ts.net",
            47022,
        ),
        ("studio.tail1234.ts.net.:1", "studio.tail1234.ts.net", 1),
        ("a.b.c.tail-1.ts.net:65535", "a.b.c.tail-1.ts.net", 65535),
        (
            "xn--bcher-kva.tail1234.ts.net:443",
            "xn--bcher-kva.tail1234.ts.net",
            443,
        ),
    ] {
        let target = ok(raw);
        assert_eq!(
            target,
            CodeJoinTarget::MagicDns {
                name: name.into(),
                port
            },
            "{raw}"
        );
        assert_eq!(target.pen_address(47021), format!("{name}:{port}"));
        assert!(target.needs_magicdns());
    }
}

#[test]
fn name_length_limits_match_pen() {
    let label63 = "a".repeat(63);
    assert_eq!(
        ok(&format!("{label63}.t.ts.net:1")),
        CodeJoinTarget::MagicDns {
            name: format!("{label63}.t.ts.net"),
            port: 1
        }
    );
    assert_eq!(
        refused(&format!("{}.t.ts.net:1", "a".repeat(64))),
        CodeJoinRefusal::NotMagicDns
    );
    // 253 bytes is the longest name: 61 + 1 + 61 + 1 + 61 + 1 + 59 + 8 (".ts.net" and the dot before it).
    let l61 = "b".repeat(61);
    let name253 = format!("{l61}.{l61}.{l61}.{}.ts.net", "c".repeat(60));
    assert_eq!(name253.len(), 253);
    assert!(matches!(
        ok(&format!("{name253}:47021")),
        CodeJoinTarget::MagicDns { .. }
    ));
    assert!(matches!(
        ok(&format!("{name253}.:65535")),
        CodeJoinTarget::MagicDns { .. }
    ));
    let name254 = format!("{l61}.{l61}.{l61}.{}.ts.net", "c".repeat(61));
    assert_eq!(name254.len(), 254);
    assert_eq!(
        refused(&format!("{name254}:1")),
        CodeJoinRefusal::NotMagicDns
    );
}

#[test]
fn other_dns_names_are_refused() {
    for raw in [
        "evil.com:80",
        "studio.tail1234.ts.net.evil.com:47021",
        "ts.net:1",
        "a.ts.net:1",
        "studio.tail1234.ts.net.evil:1",
        "studio.tail1234.ts.neta:1",
        "studio.tail1234.xts.net:1",
        "localhost:47021",
        "metadata.google.internal:80",
        "-studio.tail1234.ts.net:1",
        "studio-.tail1234.ts.net:1",
        "studio..tail1234.ts.net:1",
        ".studio.tail1234.ts.net:1",
        "studio.tail1234.ts.net..:1",
    ] {
        assert_eq!(refused(raw), CodeJoinRefusal::NotMagicDns, "{raw}");
    }
}

#[test]
fn a_name_needs_a_valid_port() {
    for raw in ["studio.tail1234.ts.net", "studio.tail1234.ts.net."] {
        assert_eq!(refused(raw), CodeJoinRefusal::MissingPort, "{raw}");
    }
    for raw in [
        "studio.tail1234.ts.net:",
        "studio.tail1234.ts.net:0",
        "studio.tail1234.ts.net:01",
        "studio.tail1234.ts.net:65536",
        "studio.tail1234.ts.net:99999",
        "studio.tail1234.ts.net:-1",
        "studio.tail1234.ts.net:1a",
        "studio.tail1234.ts.net:0x10",
    ] {
        assert_eq!(refused(raw), CodeJoinRefusal::BadPort, "{raw}");
    }
}

#[test]
fn userinfo_paths_schemes_and_whitespace_are_malformed() {
    for raw in [
        "",
        " ",
        "user@studio.tail1234.ts.net:1",
        "studio.tail1234.ts.net@evil.com:1",
        "studio.tail1234.ts.net:1/v1/node",
        "studio.tail1234.ts.net:1?x=1",
        "studio.tail1234.ts.net:1#f",
        "http://studio.tail1234.ts.net:1",
        "ws://100.64.0.20:47021",
        " studio.tail1234.ts.net:1",
        "studio.tail1234.ts.net:1 ",
        "studio .tail1234.ts.net:1",
        "studio.tail1234.ts.net :1",
        "studio\ttail1234.ts.net:1",
        "studio.tail1234.ts.net:1\n",
        "[studio.tail1234.ts.net]:1",
        "[fd7a:115c:a1e0::1]:47021",
        "studio.tail1234.ts.net:1:2",
        "studio.tail1234.ts.net:+1",
        "stu_dio.tail1234.ts.net:1",
        "stüdio.tail1234.ts.net:1",
        "studio.tail1234.ts.net%2e:1",
        "studio.tail1234.ts.net\\:1",
    ] {
        assert_eq!(refused(raw), CodeJoinRefusal::Malformed, "{raw:?}");
    }
}

#[test]
fn ip_literals_take_no_port_and_must_be_canonical() {
    for raw in [
        "100.64.0.20:47021",
        "10.0.0.2:1",
        "100.064.0.20",
        "100.64.0.20.",
        "1.2.3",
        "FD7A:115C:A1E0::20",
        "fd7a:115c:a1e0:0::20",
    ] {
        assert_eq!(refused(raw), CodeJoinRefusal::Malformed, "{raw}");
    }
}

#[test]
fn ip_literals_follow_pens_private_and_tailnet_ranges() {
    for raw in [
        "100.64.0.20",
        "100.127.255.254",
        "10.0.0.2",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.10",
        "fd7a:115c:a1e0::20",
        "fc00::1",
    ] {
        let target = ok(raw);
        let ip: IpAddr = raw.parse().unwrap();
        assert_eq!(target, CodeJoinTarget::Ip(ip));
        assert_eq!(
            target.pen_address(47021),
            std::net::SocketAddr::new(ip, 47021).to_string()
        );
        assert!(!target.needs_magicdns());
    }
    for raw in [
        "127.0.0.1",
        "0.0.0.0",
        "169.254.169.254",
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "172.32.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "::",
        "::ffff:10.0.0.1",
        "fe80::1",
        "ff02::1",
        "2001:4860:4860::8888",
    ] {
        assert_eq!(refused(raw), CodeJoinRefusal::NotAllowed, "{raw}");
    }
}

#[test]
fn a_name_needs_a_pen_that_lists_the_magicdns_feature() {
    let name = ok("studio.tail1234.ts.net:47021");
    let ip = ok("100.64.0.20");
    let with = json!({"name": "n", "features": ["join.code.relay/1", MAGICDNS_FEATURE]});
    assert_eq!(check_pen_supports(&name, &with), Ok(()));
    for status in [
        json!({"name": "n", "features": ["join.code.relay/1"]}),
        json!({"name": "n"}),
        json!({"name": "n", "features": null}),
        json!({"name": "n", "features": "join.code.magicdns/1"}),
        json!({"name": "n", "features": {"join.code.magicdns/1": true}}),
        json!({"name": "n", "features": [["join.code.magicdns/1"]]}),
        json!({"name": "n", "features": ["join.code.magicdns/1", 3]}),
        json!({"name": "n", "features": ["join.code.magicdns/1", null]}),
        json!({"name": "n", "features": ["join.code.magicdns/2", "JOIN.CODE.MAGICDNS/1", " join.code.magicdns/1"]}),
        json!(null),
    ] {
        assert_eq!(
            check_pen_supports(&name, &status),
            Err(CodeJoinRefusal::PenTooOld),
            "{status}"
        );
        assert_eq!(
            check_pen_supports(&ip, &status),
            Ok(()),
            "an IP needs no feature: {status}"
        );
    }
}

#[test]
fn refusals_carry_a_stable_code_a_reason_and_advice() {
    let all = [
        (
            CodeJoinRefusal::Malformed,
            "code_join_address_malformed",
            "invalid_request",
        ),
        (
            CodeJoinRefusal::MissingPort,
            "code_join_address_missing_port",
            "invalid_request",
        ),
        (
            CodeJoinRefusal::BadPort,
            "code_join_address_bad_port",
            "invalid_request",
        ),
        (
            CodeJoinRefusal::NotMagicDns,
            "code_join_address_not_magicdns",
            "invalid_request",
        ),
        (
            CodeJoinRefusal::NotAllowed,
            "code_join_address_not_allowed",
            "invalid_request",
        ),
        (
            CodeJoinRefusal::PenTooOld,
            "code_join_pen_too_old",
            "not_available",
        ),
    ];
    for (refusal, code, reason) in all {
        let err = refusal.command_error();
        assert_eq!(refusal.code(), code);
        assert_eq!(err.reason, reason, "{code}");
        assert_eq!(err.details, Some(json!({"refusal": code})));
        assert!(!err.message.is_empty() && !err.retryable, "{code}");
    }
}
