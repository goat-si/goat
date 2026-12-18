//! What `/v1/account-room/<account>` answers before a WebSocket exists (lane P3-D): Go's statuses and texts for the
//! account id, the entitlement (`checkAccountRoomEntitlement`, `accountroom.go:363-388`), the Upgrade header, the
//! socket reservation, and coder/websocket's handshake checks (`accept.go` `verifyClientRequest`). Ports
//! `entitlement_internal_test.go:603-670,916-933,1086-1186` and `onboarding_internal_test.go:121`.

mod p3d_account_room_support;

use goat2_pen_relay::extensions::EntitlementRefusal;
use hyper::StatusCode;
use p3d_account_room_support::*;

const ACCT: &str = "acct_room_01";

fn auth(tok: &str) -> (&'static str, String) {
    ("authorization", format!("Bearer {tok}"))
}

async fn get(
    relay: &Relay,
    account: &str,
    extra: &[(&str, &str)],
) -> (StatusCode, hyper::HeaderMap, String) {
    let mut headers: Vec<(&str, &str)> = UPGRADE_HEADERS.to_vec();
    headers.extend_from_slice(extra);
    http(
        relay,
        "GET",
        &format!("/v1/account-room/{account}"),
        &headers,
    )
    .await
}

fn assert_go_error(got: &(StatusCode, hyper::HeaderMap, String), status: u16, text: &str) {
    assert_eq!(
        got.0.as_u16(),
        status,
        "status for {text:?}: body {:?}",
        got.2
    );
    assert_eq!(got.2, format!("{text}\n"));
    assert_eq!(
        got.1.get("content-type").unwrap(),
        "text/plain; charset=utf-8"
    );
    assert_eq!(got.1.get("x-content-type-options").unwrap(), "nosniff");
}

#[tokio::test]
async fn p3d_without_a_verifier_every_account_room_is_refused_403() {
    let relay = start(FakeGate::unconfigured(), FakeHost::new()).await;
    let got = get(&relay, ACCT, &[]).await;
    assert_go_error(&got, 403, "relay entitlement verifier not configured");
    assert_eq!(dial_status(&relay, ACCT, Some("tok")).await, 403);
    // The account id is checked first, verifier or not.
    assert_go_error(&get(&relay, "_bad", &[]).await, 400, "bad account id");
    relay.settled().await;
}

#[tokio::test]
async fn p3d_entitlement_refusals_keep_go_statuses_and_texts() {
    let gate = FakeGate::new();
    gate.grant("other", FakeGrant::account("acct_other_99"));
    gate.grant(
        "norelay",
        FakeGrant {
            can_relay: false,
            ..FakeGrant::account(ACCT)
        },
    );
    gate.refuse("revoked", EntitlementRefusal::Revoked);
    gate.refuse("forged", EntitlementRefusal::Invalid);
    let scoped = |scopes: &[&str]| FakeGrant {
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        ..FakeGrant::account(ACCT)
    };
    gate.grant("uplink-only", scoped(&["uplink"]));
    gate.grant("onboarding", scoped(&["account", "onboarding"]));
    for (i, s) in [
        "relay",
        "account_room",
        "account-room",
        "relay:account_room",
    ]
    .iter()
    .enumerate()
    {
        gate.grant(&format!("ok{i}"), scoped(&["uplink", s]));
    }
    gate.grant("unscoped", FakeGrant::account(ACCT));
    let relay = start(gate, FakeHost::new()).await;

    assert_go_error(
        &get(&relay, ACCT, &[]).await,
        403,
        "relay entitlement required",
    );
    for (tok, text) in [
        ("forged", "invalid relay entitlement"),
        ("unknown", "invalid relay entitlement"),
        ("revoked", "relay entitlement revoked"),
        ("norelay", "relay disabled for entitlement"),
        ("uplink-only", "entitlement scope denied"),
        ("onboarding", "entitlement scope denied"),
        ("other", "entitlement account mismatch"),
    ] {
        let (k, v) = auth(tok);
        assert_go_error(&get(&relay, ACCT, &[(k, &v)]).await, 403, text);
    }
    // An empty id never reaches the handler: the route needs one non-empty segment (404, as in Go).
    let (k, v) = auth("unscoped");
    assert_eq!(get(&relay, "", &[(k, &v)]).await.0, StatusCode::NOT_FOUND);
    for id in [
        "_acct",
        "-acct",
        ".acct",
        "acct..1",
        "a@b",
        &"a".repeat(129),
    ] {
        let (k, v) = auth("unscoped");
        assert_go_error(&get(&relay, id, &[(k, &v)]).await, 400, "bad account id");
    }
    for tok in ["ok0", "ok1", "ok2", "ok3", "unscoped"] {
        assert_eq!(
            dial_status(&relay, ACCT, Some(tok)).await,
            101,
            "token {tok}"
        );
    }
    relay.settled().await;
}

#[tokio::test]
async fn p3d_an_upgrade_header_naming_websocket_is_required_426() {
    let gate = FakeGate::new();
    gate.grant("tok", FakeGrant::account(ACCT));
    let relay = start(gate, FakeHost::new()).await;
    let (k, v) = auth("tok");
    let plain = http(
        &relay,
        "GET",
        &format!("/v1/account-room/{ACCT}"),
        &[(k, &v)],
    )
    .await;
    assert_go_error(&plain, 426, "websocket upgrade required");
    // Go reads the first Upgrade value whole (`Header.Get`), so a list is refused before the handshake checks.
    let listed = http(
        &relay,
        "GET",
        &format!("/v1/account-room/{ACCT}"),
        &[
            (k, &v),
            ("upgrade", "websocket, h2c"),
            ("connection", "Upgrade"),
        ],
    )
    .await;
    assert_go_error(&listed, 426, "websocket upgrade required");
    // Case does not matter, as with strings.EqualFold.
    let mixed = http(
        &relay,
        "GET",
        &format!("/v1/account-room/{ACCT}"),
        &[
            (k, &v),
            ("upgrade", "WebSocket"),
            ("connection", "keep-alive, Upgrade"),
            ("sec-websocket-version", "13"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ],
    )
    .await;
    assert_eq!(mixed.0, StatusCode::SWITCHING_PROTOCOLS);
    relay.settled().await;
}

#[tokio::test]
async fn p3d_a_source_past_its_socket_cap_is_refused_429() {
    let gate = FakeGate::new();
    gate.grant("tok", FakeGrant::account("acct_replay_40"));
    let mut host = FakeHost::new();
    host.max_per_source = 1;
    let relay = start(gate, host).await;
    let first = join(&relay, "acct_replay_40", "tok", &tag(1)).await;
    let (k, v) = auth("tok");
    assert_go_error(
        &get(&relay, "acct_replay_40", &[(k, &v)]).await,
        429,
        "too many sockets",
    );
    assert_eq!(
        dial_status(&relay, "acct_replay_40", Some("tok")).await,
        429
    );
    drop(first);
    relay.settled().await;
    let again = join(&relay, "acct_replay_40", "tok", &tag(1)).await;
    drop(again);
    relay.settled().await;
}

#[tokio::test]
async fn p3d_handshake_checks_follow_coder_websocket() {
    let gate = FakeGate::new();
    gate.grant("tok", FakeGrant::account(ACCT));
    let relay = start(gate, FakeHost::new()).await;
    let (k, v) = auth("tok");
    let path = format!("/v1/account-room/{ACCT}");
    let base = |skip: &str| -> Vec<(&'static str, &'static str)> {
        UPGRADE_HEADERS
            .iter()
            .copied()
            .filter(|(h, _)| *h != skip)
            .collect()
    };
    let with = |mut h: Vec<(&'static str, &'static str)>,
                extra: &[(&'static str, &'static str)]| {
        h.extend_from_slice(extra);
        h
    };

    let mut h = base("connection");
    h.push((k, &v));
    let got = http(&relay, "GET", &path, &h).await;
    assert_go_error(
        &got,
        426,
        r#"WebSocket protocol violation: Connection header "" does not contain Upgrade"#,
    );
    assert_eq!(got.1.get("upgrade").unwrap(), "websocket");

    let mut h = with(base("connection"), &[("connection", "keep-alive")]);
    h.push((k, &v));
    let got = http(&relay, "GET", &path, &h).await;
    assert_go_error(
        &got,
        426,
        r#"WebSocket protocol violation: Connection header "keep-alive" does not contain Upgrade"#,
    );

    let mut h = base("");
    h.push((k, &v));
    let got = http(&relay, "POST", &path, &h).await;
    assert_go_error(
        &got,
        405,
        r#"WebSocket protocol violation: handshake request method is not GET but "POST""#,
    );

    let mut h = with(
        base("sec-websocket-version"),
        &[("sec-websocket-version", "12")],
    );
    h.push((k, &v));
    let got = http(&relay, "GET", &path, &h).await;
    assert_go_error(
        &got,
        400,
        r#"unsupported WebSocket protocol version (only 13 is supported): "12""#,
    );
    assert_eq!(got.1.get("sec-websocket-version").unwrap(), "13");

    let mut h = base("sec-websocket-key");
    h.push((k, &v));
    let got = http(&relay, "GET", &path, &h).await;
    assert_go_error(
        &got,
        400,
        "WebSocket protocol violation: missing Sec-WebSocket-Key",
    );

    let mut h = with(
        base(""),
        &[("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")],
    );
    h.push((k, &v));
    let got = http(&relay, "GET", &path, &h).await;
    assert_go_error(
        &got,
        400,
        "WebSocket protocol violation: multiple Sec-WebSocket-Key headers",
    );

    for bad in [
        "abc",
        "dGhlIHNhbXBsZSBub25jZQ",
        "not base64!",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let mut h = with(base("sec-websocket-key"), &[("sec-websocket-key", bad)]);
        h.push((k, &v));
        let got = http(&relay, "GET", &path, &h).await;
        let quoted = format!("{bad:?}");
        assert_go_error(
            &got,
            400,
            &format!(
                "WebSocket protocol violation: invalid Sec-WebSocket-Key {quoted}, must be a 16 byte base64 encoded string"
            ),
        );
    }

    // Go's StdEncoding ignores non-zero trailing bits ("dGhlIHNhbXBsZSBub25jZR==" decodes like "...ZQ==").
    let mut h = with(
        base("sec-websocket-key"),
        &[("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZR==")],
    );
    h.push((k, &v));
    assert_eq!(
        http(&relay, "GET", &path, &h).await.0,
        StatusCode::SWITCHING_PROTOCOLS
    );

    // A valid handshake: RFC 6455's accept value, no compression even when offered.
    let mut h = with(
        base(""),
        &[(
            "sec-websocket-extensions",
            "permessage-deflate; client_max_window_bits",
        )],
    );
    h.push((k, &v));
    let got = http(&relay, "GET", &path, &h).await;
    assert_eq!(got.0, StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(
        got.1.get("sec-websocket-accept").unwrap(),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
    assert_eq!(got.1.get("upgrade").unwrap(), "websocket");
    assert!(got.1.get("sec-websocket-extensions").is_none());
    relay.settled().await;
}
