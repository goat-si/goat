//! Lane P1-A tokens: the Rust port against Go. pen/conformance-vectors/host/proto-tokens.json is written by
//! pen/conformance-vectors/host/proto_test.go (Go's net/url, wire.RelayOrigin, mesh.ValidRelayList,
//! mesh.ParseToken, mesh.Subject, mesh.ValidMintID, login.ValidTempWebOrigin, the daemon's tempWebIdentityLine);
//! pen/protocol/vectors/token.json and service.json are the protocol vectors; the pairing QR writer round-trips every
//! valid code in pen/conformance-vectors/03-relay-protocol.json through the facade's reader.
//!
//! Every refusal is compared with Go's err.Error() text. The one place Rust answers differently is an invite token Go
//! accepts whose relay bytes are not UTF-8: a Rust token holds its relays as strings, so it refuses with
//! TokenError::RelayNotUtf8. Every such entry is asserted to be refused, never silently skipped.

use goat2_pen_proto::tokens::gourl::{self, GoUrl};
use goat2_pen_proto::tokens::invite::{go_simple_lower, is_loopback_host};
use goat2_pen_proto::tokens::{
    InviteToken, MemberIdentity, PairingQrFields, Subject, TempWebIdentity, TokenError,
    client_identity_line, decode_key32, decode_secret32, encode_pairing_qr, member_identity_line,
    pairing_identity_line, parse_answer, relay_origin, service_challenge_line,
    service_identity_line, service_mac, temp_web_identity_line, valid_mint_id, valid_relay_list,
    valid_temp_web_origin,
};
use goat2_pen_proto::wire::{ChannelTag, PairingQrError, decode_pairing_qr};
use serde_json::Value;
use std::net::SocketAddr;
use zeroize::Zeroizing;

fn read(path: &str) -> Value {
    let full = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}")))
        .unwrap()
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex_field(v: &Value, name: &str) -> Vec<u8> {
    unhex(v[name].as_str().unwrap_or_else(|| panic!("{name} in {v}")))
}

fn tokens_file() -> Value {
    read("pen/conformance-vectors/host/proto-tokens.json")
}

/// Whether a URL that Go parses has a host Rust can hold: Go goes on with U+FFFD where Rust refuses.
fn host_is_utf8(raw: &[u8]) -> bool {
    gourl::parse(raw).is_ok_and(|u| std::str::from_utf8(u.hostname()).is_ok())
}

#[test]
fn go_unicode_tables() {
    let v = tokens_file();
    let mut lower = std::collections::HashMap::new();
    for pair in v["lower"].as_array().unwrap() {
        let r = char::from_u32(pair[0].as_u64().unwrap() as u32).unwrap();
        let l = char::from_u32(pair[1].as_u64().unwrap() as u32).unwrap();
        lower.insert(r, l);
    }
    let mut wrong = Vec::new();
    for c in (0..=0x10ffffu32).filter_map(char::from_u32) {
        let want = lower.get(&c).copied().unwrap_or(c);
        if go_simple_lower(c) != want {
            wrong.push(format!(
                "U+{:04X}: Go U+{:04X}, Rust U+{:04X}",
                c as u32,
                want as u32,
                go_simple_lower(c) as u32
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "Unicode {} lowercase differs: {wrong:?}",
        v["unicodeVersion"]
    );
    // equal_fold_localhost knows only the s / U+017F and k / U+212A partners.
    for (letter, orbit) in v["folds"].as_object().unwrap() {
        let want: &[u64] = match letter.as_str() {
            "k" => &[0x212a],
            "s" => &[0x17f],
            _ => &[],
        };
        let got: Vec<u64> = orbit
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_u64().unwrap())
            .collect();
        assert_eq!(got, want, "fold orbit of {letter}");
    }
}

fn parsed_matches(go: &Value, rust: &GoUrl) -> bool {
    let user_ok = match (&go["user"], &rust.user) {
        (Value::Null, None) => true,
        (u, Some(r)) if !u.is_null() => {
            hex_field(u, "username") == r.username
                && u["hasPassword"].as_bool() == Some(r.password.is_some())
                && hex_field(u, "password") == r.password.clone().unwrap_or_default()
        }
        _ => false,
    };
    user_ok
        && hex_field(go, "scheme") == rust.scheme
        && hex_field(go, "opaque") == rust.opaque
        && hex_field(go, "host") == rust.host
        && hex_field(go, "path") == rust.path
        && go["omitHost"].as_bool() == Some(rust.omit_host)
        && go["forceQuery"].as_bool() == Some(rust.force_query)
        && hex_field(go, "rawQuery") == rust.raw_query
        && hex_field(go, "fragment") == rust.fragment
        && hex_field(go, "hostname") == rust.hostname()
        && hex_field(go, "port") == rust.port()
}

#[test]
fn relay_urls_match_go() {
    let v = tokens_file();
    let pair_relay = v["pairRelay"].as_str().unwrap().as_bytes().to_vec();
    let urls = v["urls"].as_array().unwrap();
    assert!(urls.len() >= 200);
    let (mut refusals, mut not_utf8) = (0, 0);
    for case in urls {
        let raw = hex_field(case, "url");
        let shown = String::from_utf8_lossy(&raw).into_owned();
        // Go's err.Error() for each check, None when Go accepted.
        let go_error = |field: &str| case[field].as_str().map(str::to_owned);
        match (&case["parse"], gourl::parse(&raw)) {
            (Value::Null, Err(e)) => assert_eq!(
                Some(e.to_string()),
                go_error("parseError"),
                "url.Parse({shown:?})"
            ),
            (go, Ok(rust)) if !go.is_null() => assert!(
                parsed_matches(go, &rust),
                "url.Parse({shown:?}): Go {go}, Rust {rust:?}"
            ),
            (go, rust) => panic!("url.Parse({shown:?}): Go {go}, Rust {rust:?}"),
        }
        let want_origin = match case["origin"].as_str() {
            Some(origin) => Ok(origin.to_owned()),
            None => Err(go_error("originError").unwrap_or_default()),
        };
        assert_eq!(
            relay_origin(&raw).map_err(|e| e.to_string()),
            want_origin,
            "RelayOrigin({shown:?})"
        );
        for (field, list) in [
            ("single", vec![raw.clone()]),
            ("pair", vec![raw.clone(), pair_relay.clone()]),
            ("twice", vec![raw.clone(), raw.clone()]),
        ] {
            let want = go_error(&format!("{field}Error"));
            assert_eq!(
                case[field].as_bool(),
                Some(want.is_none()),
                "{field} {shown:?}"
            );
            assert_eq!(
                valid_relay_list(&list).err().map(|e| e.to_string()),
                want,
                "ValidRelayList {field} {shown:?}"
            );
            refusals += usize::from(want.is_some());
        }
        if std::str::from_utf8(&raw).is_err() || !host_is_utf8(&raw) {
            not_utf8 += 1;
        }
    }
    assert!(
        refusals >= 200 && not_utf8 > 0,
        "{refusals} refusals, {not_utf8} not UTF-8"
    );
}

fn channel(name: &str) -> ChannelTag {
    match name {
        "release" => ChannelTag::Release,
        "dev" => ChannelTag::Dev,
        other => panic!("channel {other}"),
    }
}

#[test]
fn invite_tokens_match_go() {
    let v = tokens_file();
    let tokens = v["tokens"].as_array().unwrap();
    assert!(tokens.len() >= 100);
    let (mut ok, mut refused, mut not_utf8) = (0, 0, 0);
    for case in tokens {
        let name = case["name"].as_str().unwrap();
        let ch = channel(case["channel"].as_str().unwrap());
        let text = case["token"].as_str().unwrap();
        let rust = InviteToken::parse(ch, text);
        if !case["ok"].as_bool().unwrap() {
            // ParseToken's err.Error(), byte for byte: the control wire carries it (pen/internal/daemon/ops.go:194-196).
            assert_eq!(
                rust.as_ref().err().map(ToString::to_string).as_deref(),
                case["error"].as_str(),
                "{name} {ch:?}"
            );
            refused += 1;
            continue;
        }
        let relays: Vec<Vec<u8>> = case["relays"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| unhex(r.as_str().unwrap()))
            .collect();
        if relays.iter().any(|r| std::str::from_utf8(r).is_err()) {
            // Go accepted it; a Rust token holds its relays as strings, so it refuses only here.
            assert_eq!(
                rust.as_ref().err(),
                Some(&TokenError::RelayNotUtf8),
                "{name} {ch:?}: a relay that is not UTF-8 must be refused"
            );
            not_utf8 += 1;
            continue;
        }
        let token = rust.unwrap_or_else(|e| panic!("{name} {ch:?}: Go accepted, Rust {e}"));
        assert_eq!(
            token.sign_pub.as_slice(),
            hex_field(case, "signPub"),
            "{name}"
        );
        assert_eq!(
            token.noise_pub.as_slice(),
            hex_field(case, "noisePub"),
            "{name}"
        );
        assert_eq!(token.secret.as_slice(), hex_field(case, "secret"), "{name}");
        let want: Vec<String> = relays
            .into_iter()
            .map(|r| String::from_utf8(r).unwrap())
            .collect();
        assert_eq!(token.relays, want, "{name}");
        // Token.String: Go's own encoding of an unmutated token is byte-for-byte Rust's.
        let encoded = token.encode(ch);
        if !name.starts_with("base") && !name.starts_with("raw") && !name.starts_with("prefix") {
            assert_eq!(encoded.as_str(), text, "{name} {ch:?}");
        }
        assert_eq!(
            InviteToken::parse(ch, &encoded).as_ref(),
            Ok(&token),
            "{name} round trip"
        );
        ok += 1;
    }
    assert!(
        ok > 0 && refused > 0 && not_utf8 > 0,
        "{ok} ok, {refused} refused, {not_utf8} not UTF-8"
    );
}

#[test]
fn protocol_token_vectors() {
    let v = read("pen/protocol/vectors/token.json");
    for case in v["valid"].as_array().unwrap() {
        let text = case["token"].as_str().unwrap();
        let token = InviteToken::parse(ChannelTag::Release, text).unwrap();
        assert_eq!(token.sign_pub.as_slice(), hex_field(&v, "signPub"));
        assert_eq!(token.noise_pub.as_slice(), hex_field(&v, "noisePub"));
        assert_eq!(token.secret.as_slice(), hex_field(&v, "secret"));
        let relays: Vec<&str> = case["relays"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap())
            .collect();
        assert_eq!(token.relays, relays);
        assert_eq!(token.encode(ChannelTag::Release).as_str(), text);
        assert!(InviteToken::parse(ChannelTag::Dev, text).is_err());
    }
    for case in v["invalid"].as_array().unwrap() {
        let text = case["token"].as_str().unwrap();
        assert!(
            InviteToken::parse(ChannelTag::Release, text).is_err(),
            "{}",
            case["why"]
        );
    }
}

#[test]
fn subjects_and_mint_ids_match_go() {
    let v = tokens_file();
    let (mut decoded, mut replaced) = (0, 0);
    for case in v["subjects"].as_array().unwrap() {
        let body = hex_field(case, "body");
        let shown = String::from_utf8_lossy(&body).into_owned();
        let rust = Subject::from_go_json(&body);
        if !case["ok"].as_bool().unwrap() {
            assert!(
                rust.is_err(),
                "json.Unmarshal refused {shown:?}, Rust accepted {rust:?}"
            );
            continue;
        }
        if case["replaced"].as_bool().unwrap() {
            // Go decoded U+FFFD in place of bad UTF-8 or a lone surrogate; such a subject is never valid in Go.
            assert!(!case["valid"].as_bool().unwrap(), "{shown:?}");
            assert!(
                rust.as_ref().map_or(true, |s| !s.valid()),
                "{shown:?}: {rust:?}"
            );
            replaced += 1;
            continue;
        }
        let subject =
            rust.unwrap_or_else(|e| panic!("json.Unmarshal accepted {shown:?}, Rust: {e}"));
        assert_eq!(
            subject.sign_pub.as_bytes(),
            hex_field(case, "signPub"),
            "{shown:?}"
        );
        assert_eq!(
            subject.noise_pub.as_bytes(),
            hex_field(case, "noisePub"),
            "{shown:?}"
        );
        assert_eq!(
            subject.name.as_bytes(),
            hex_field(case, "name"),
            "{shown:?}"
        );
        assert_eq!(
            subject.valid(),
            case["valid"].as_bool().unwrap(),
            "Valid {shown:?}"
        );
        decoded += 1;
    }
    assert!(decoded > 0 && replaced > 0);
    for case in v["mintIds"].as_array().unwrap() {
        let id = case["value"].as_str().unwrap();
        assert_eq!(
            valid_mint_id(id),
            case["ok"].as_bool().unwrap(),
            "ValidMintID({id:?})"
        );
    }
}

#[test]
fn temp_web_matches_go() {
    let v = tokens_file();
    for case in v["tempWebOrigins"].as_array().unwrap() {
        let origin = case["origin"].as_str().unwrap();
        assert_eq!(
            valid_temp_web_origin(origin, true),
            case["loopback"].as_bool().unwrap(),
            "{origin:?} loopback"
        );
        assert_eq!(
            valid_temp_web_origin(origin, false),
            case["hosted"].as_bool().unwrap(),
            "{origin:?} hosted"
        );
    }
    let mut rendered = 0;
    for case in v["tempWebLines"].as_array().unwrap() {
        let s = |f: &str| case[f].as_str().unwrap();
        let web = TempWebIdentity {
            session_id: s("sessionId"),
            noise_pub: s("noisePub"),
            origin: s("origin"),
            expires_at_ms: case["expiresAtMs"].as_u64().unwrap(),
            idle_timeout_ms: case["idleTimeoutMs"].as_u64().unwrap(),
            approver_phone_id: s("approverPhoneId"),
        };
        let line = temp_web_identity_line(s("mesh"), s("self"), &web, s("service"));
        assert_eq!(line.as_deref(), case["line"].as_str(), "{}", s("name"));
        rendered += usize::from(line.is_some());
    }
    assert!(rendered > 1);
}

#[test]
fn loopback_hosts() {
    for host in [
        "localhost",
        "LOCALHOST",
        "localho\u{17f}t",
        "127.0.0.1",
        "::1",
        "::ffff:127.0.0.1",
    ] {
        assert!(is_loopback_host(host.as_bytes()), "{host}");
    }
    for host in [
        "localhost.",
        "local\u{212a}host",
        "::1%lo0",
        "128.0.0.1",
        "localhos",
        "\u{ff}",
    ] {
        assert!(!is_loopback_host(host.as_bytes()), "{host}");
    }
}

#[test]
fn service_delivery_vectors() {
    let v = read("pen/protocol/vectors/service.json");
    let field = |name: &str| v[name].as_str().unwrap();
    let key = decode_key32(field("key")).unwrap();
    let nd = decode_key32(field("nd")).unwrap();
    let ng = decode_key32(field("ng")).unwrap();
    let line1 = service_challenge_line(&nd);
    assert_eq!(line1, field("line1"));
    let client_id = v["client"]["id"].as_str().unwrap();
    let client_noise = v["client"]["noisePub"].as_str().unwrap();
    let client = client_identity_line(
        field("mesh"),
        field("self"),
        client_id,
        client_noise,
        field("name"),
        false,
    );
    assert_eq!(client.as_deref(), Some(field("clientIdentity")));
    let pairing = &v["pairing"];
    let p = |f: &str| pairing[f].as_str().unwrap();
    let pairing_line = pairing_identity_line(
        field("mesh"),
        field("self"),
        p("invite"),
        p("noisePub"),
        p("sas"),
        field("name"),
    );
    assert_eq!(pairing_line.as_deref(), Some(field("pairingIdentity")));
    let caller = &v["caller"];
    let c = |f: &str| caller[f].as_str().unwrap();
    let member = MemberIdentity {
        node_id: c("nodeId"),
        sign_pub: c("signPub"),
        noise_pub: c("noisePub"),
        name: c("name"),
    };
    let identity = member_identity_line(field("mesh"), field("self"), &member, field("name"));
    assert_eq!(identity.as_deref(), Some(field("identity")));
    let answer = service_mac(&key, "goat2-pen-svc/1 goat", &[&nd, &ng]);
    assert_eq!(decode_key32(field("answer")), Some(answer));
    assert_eq!(parse_answer(field("line2").as_bytes()), Some((ng, answer)));
    for reject in v["rejectLine2"].as_array().unwrap() {
        assert!(
            parse_answer(reject["line"].as_str().unwrap().as_bytes()).is_none(),
            "{}",
            reject["why"]
        );
    }
    let mut written = vec![line1];
    for (identity, proof, line) in [
        ("identity", "proof", "line3"),
        ("clientIdentity", "clientProof", "clientLine3"),
        ("pairingIdentity", "pairingProof", "pairingLine3"),
    ] {
        let j = field(identity).as_bytes();
        let mac = service_mac(&key, "goat2-pen-svc/1 pen", &[&nd, &ng, j]);
        assert_eq!(decode_key32(field(proof)), Some(mac), "{proof}");
        let line3 = service_identity_line(j, &mac);
        assert_eq!(line3, field(line).as_bytes());
        written.push(String::from_utf8(line3).unwrap());
    }
    // Lines 1 and 3 are read by the program (crates/goat2-mesh/src/pen/service_tests.rs); the node only writes them.
    // What the node writes for these inputs is none of the lines a reader must refuse, except the client and pairing
    // lines only a member-only (v1.2) reader refuses: those are exactly the node's client and pairing line 3.
    let mut member_only = 0;
    for list in [
        "rejectLine1",
        "rejectLine3",
        "rejectClientLine3",
        "rejectPairingLine3",
    ] {
        for reject in v[list].as_array().unwrap() {
            let line = reject["line"].as_str().unwrap();
            let why = reject["why"].as_str().unwrap();
            if list == "rejectLine3" && why.contains("member-only (v1.2) reader") {
                assert!(
                    written[2..].iter().any(|w| w == line),
                    "{why}: not the node's own line"
                );
                member_only += 1;
                continue;
            }
            assert!(
                !written.iter().any(|w| w == line),
                "{list} {}: the node wrote it",
                reject["why"]
            );
        }
    }
    assert_eq!(member_only, 2);
    // The node-side input refusals of pen/internal/daemon/services_vectors_test.go:203-221.
    for bad in [
        [
            "mesh",
            "ssssssssssssssssssssssssss",
            client_id,
            client_noise,
            "goat",
        ],
        [
            field("mesh"),
            field("self"),
            "DDDDDDDDDDDDDDDDDDDDDDDDDD",
            client_noise,
            "goat",
        ],
        [
            field("mesh"),
            field("self"),
            client_id,
            &format!("{client_noise}="),
            "goat",
        ],
        [field("mesh"), field("self"), client_id, client_noise, "pen"],
    ] {
        assert!(
            client_identity_line(bad[0], bad[1], bad[2], bad[3], bad[4], false).is_none(),
            "{bad:?}"
        );
    }
    let short_invite = format!("{}=", &p("invite")[..15]);
    assert!(
        pairing_identity_line(
            field("mesh"),
            field("self"),
            &short_invite,
            p("noisePub"),
            p("sas"),
            "goat"
        )
        .is_none()
    );
    assert!(
        pairing_identity_line(
            field("mesh"),
            field("self"),
            p("invite"),
            p("noisePub"),
            &p("sas")[..42],
            "goat"
        )
        .is_none()
    );
}

/// The relay URLs a code carries, as written (the reader returns their normalized origins).
fn written_relays(payload: &[u8]) -> Vec<String> {
    let mut at = 86;
    (0..payload[85])
        .map(|_| {
            let len = usize::from(payload[at]);
            let relay = String::from_utf8(payload[at + 1..at + 1 + len].to_vec()).unwrap();
            at += 1 + len;
            relay
        })
        .collect()
}

fn refusal(r: Result<Zeroizing<Vec<u8>>, PairingQrError>) -> &'static str {
    match r {
        Err(PairingQrError::Rejected { code, .. }) => code,
        Ok(_) => "ok",
    }
}

#[test]
fn pairing_qr_writer_round_trips_the_reader_vectors() {
    let v = read("pen/conformance-vectors/03-relay-protocol.json");
    let compiled: Vec<&str> = v["compiledRelays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    let mut round_trips = 0;
    let mut last_valid = None;
    for case in v["pairingQRs"].as_array().unwrap() {
        let payload = unhex(case["payloadHex"].as_str().unwrap());
        let name = case["name"].as_str().unwrap();
        if !case["valid"].as_bool().unwrap() {
            continue;
        }
        let now = case["nowSeconds"].as_u64().unwrap();
        let read = decode_pairing_qr(&payload, &compiled, now).unwrap();
        let relays = written_relays(&payload);
        let relay_refs: Vec<&str> = relays.iter().map(String::as_str).collect();
        let direct: Vec<SocketAddr> = read.direct.iter().map(|d| d.parse().unwrap()).collect();
        let fields = PairingQrFields {
            version: read.version,
            node_id: &read.node_id,
            server_noise_pub: read.server_noise_pub,
            secret: &read.secret,
            expires_at: read.expires_at,
            relays: &relay_refs,
            direct: &direct,
        };
        assert_eq!(
            encode_pairing_qr(&fields, &compiled).unwrap().as_slice(),
            payload.as_slice(),
            "{name}"
        );
        assert_eq!(
            decode_pairing_qr(&payload, &compiled, now).unwrap(),
            read,
            "{name}"
        );
        round_trips += 1;
        last_valid = Some((read, relays));
    }
    assert!(round_trips >= 4, "{round_trips} valid codes");
    // The reader's refusals, from the writer's side, on the last valid code's fields.
    let (read, relays) = last_valid.unwrap();
    let relay_refs: Vec<&str> = relays.iter().map(String::as_str).collect();
    let direct: Vec<SocketAddr> = read.direct.iter().map(|d| d.parse().unwrap()).collect();
    let base = PairingQrFields {
        version: 2,
        node_id: &read.node_id,
        server_noise_pub: read.server_noise_pub,
        secret: &read.secret,
        expires_at: read.expires_at,
        relays: &relay_refs,
        direct: &direct,
    };
    let one = |s: &str| -> SocketAddr { s.parse().unwrap() };
    let dup = [one("10.0.0.5:47021"), one("10.0.0.5:47021")];
    let five: Vec<SocketAddr> = (1..=5).map(|i| one(&format!("10.0.0.{i}:1"))).collect();
    for (want, fields) in [
        (
            "server-key",
            PairingQrFields {
                server_noise_pub: [0; 32],
                ..base.clone()
            },
        ),
        (
            "direct-address",
            PairingQrFields {
                direct: &[one("8.8.8.8:47021")],
                ..base.clone()
            },
        ),
        (
            "direct-address",
            PairingQrFields {
                direct: &[one("127.0.0.1:47021")],
                ..base.clone()
            },
        ),
        (
            "direct-address",
            PairingQrFields {
                direct: &[one("[::ffff:10.0.0.1]:1")],
                ..base.clone()
            },
        ),
        (
            "direct-address",
            PairingQrFields {
                direct: &[one("[fe80::1]:1")],
                ..base.clone()
            },
        ),
        (
            "direct-port",
            PairingQrFields {
                direct: &[one("10.0.0.5:0")],
                ..base.clone()
            },
        ),
        (
            "direct-duplicate",
            PairingQrFields {
                direct: &dup,
                ..base.clone()
            },
        ),
        (
            "direct-count",
            PairingQrFields {
                direct: &five,
                ..base.clone()
            },
        ),
        (
            "direct-count",
            PairingQrFields {
                version: 1,
                ..base.clone()
            },
        ),
        (
            "relay-duplicate",
            PairingQrFields {
                relays: &[
                    "https://158-180-76-7.sslip.io",
                    "wss://158-180-76-7.sslip.io:443",
                ],
                ..base.clone()
            },
        ),
        (
            "relay-not-allowed",
            PairingQrFields {
                relays: &["https://evil.example.com"],
                ..base.clone()
            },
        ),
        (
            "relay-url",
            PairingQrFields {
                relays: &["https://158-180-76-7.sslip.io/x"],
                ..base.clone()
            },
        ),
        (
            "relay-url",
            PairingQrFields {
                relays: &["http://158-180-76-7.sslip.io"],
                ..base.clone()
            },
        ),
        (
            "relay-url",
            PairingQrFields {
                relays: &["https://a b"],
                ..base.clone()
            },
        ),
        (
            "relay-length",
            PairingQrFields {
                relays: &[""],
                ..base.clone()
            },
        ),
        (
            "relay-count",
            PairingQrFields {
                relays: &["https://a", "https://b", "https://c"],
                ..base.clone()
            },
        ),
        (
            "relay-count",
            PairingQrFields {
                relays: &[],
                direct: &[],
                ..base.clone()
            },
        ),
        (
            "version",
            PairingQrFields {
                version: 3,
                ..base.clone()
            },
        ),
        (
            "node-id",
            PairingQrFields {
                node_id: "AAAAAAAAAAAAAAAAAAAAAAAAAA",
                ..base.clone()
            },
        ),
    ] {
        assert_eq!(
            refusal(encode_pairing_qr(&fields, &v_compiled(&v))),
            want,
            "{fields:?}"
        );
    }
    let long = format!("https://{}.example", "a".repeat(60));
    let fields = PairingQrFields {
        relays: &[long.as_str()],
        ..base
    };
    assert_eq!(
        refusal(encode_pairing_qr(&fields, &v_compiled(&v))),
        "relay-length"
    );
}

fn v_compiled(v: &Value) -> Vec<&str> {
    v["compiledRelays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect()
}

/// Lane P1-A review finding P1-2 (tokens part): no Debug output shows an invite secret, a token's text, a pairing QR
/// payload or a decoded PSK.
#[test]
fn secrets_stay_out_of_debug() {
    use base64::Engine as _;
    let secret = [0x5a; 32];
    let secret_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret);
    let token = InviteToken {
        sign_pub: [1; 32],
        noise_pub: [2; 32],
        secret: Zeroizing::new(secret),
        relays: vec!["https://a.example".into()],
    };
    let text = token.encode(ChannelTag::Release);
    let parsed = InviteToken::parse(ChannelTag::Release, &text).unwrap();
    assert_eq!(*parsed.secret, secret);
    let fields = PairingQrFields {
        version: 1,
        node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        server_noise_pub: [1; 32],
        secret: &secret,
        expires_at: 10,
        relays: &["https://relay.example"],
        direct: &[],
    };
    let payload = encode_pairing_qr(&fields, &["https://relay.example"]).unwrap();
    assert_eq!(&payload[49..81], secret.as_slice());
    let psk = decode_secret32(&secret_b64).unwrap();
    assert_eq!(*psk, secret);
    assert_eq!(decode_key32(&secret_b64), Some(secret));
    for shown in [
        format!("{token:?}"),
        format!("{parsed:?}"),
        format!("{text:?}"),
        format!("{fields:?}"),
        format!("{payload:?}"),
        format!("{psk:?}"),
    ] {
        // 0x5a is 90; the keys around it are 1s and 2s.
        assert!(
            !shown.contains("90")
                && !shown.contains(&secret_b64[..8])
                && !shown.contains(&text[10..30]),
            "a secret leaked through Debug: {shown}"
        );
    }
}
