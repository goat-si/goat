//! Handler tests for registration, unregistration and routing (`push_test.go`: ownership, replay, bad requests,
//! disabled service, capacity; plus Go's exact statuses, texts and headers).

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};

use super::serve_push;
use crate::extensions::push::http::push_unregister_message;
use crate::extensions::push::service::PushConfig;
use crate::extensions::push::service::testutil::{
    ACCT, Env, FakeGate, IOS_TOKEN, b64, ident, signed_reg,
};

#[tokio::test]
async fn p3d_register_ownership_replay_and_unregister() {
    let e = Env::new(PushConfig::default(), false);
    let (phone, thief) = (ident(), ident());
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let ts = e.now_ms();
    let r = signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts);
    let (code, body) = e.put(&r, &ent).await;
    assert!(
        code == 200 && body.contains(r#""registered":true"#),
        "register: {code} {body}"
    );
    // The same signed request again is a replay.
    assert_eq!(e.put(&r, &ent).await, (409, "stale timestamp\n".into()));
    // Another key holding a valid entitlement for the same account cannot take the device over.
    let thief_ent = e.gate.ent(ACCT, "", &["client"]);
    let hijack = signed_reg(
        &thief,
        ACCT,
        "dev-1",
        "ios",
        &"ff".repeat(32),
        "production",
        ts + 5,
    );
    assert_eq!(
        e.put(&hijack, &thief_ent).await,
        (403, "device registered to another key\n".into())
    );
    assert_eq!(
        e.del(&thief, ACCT, "dev-1", ts + 6, &ent).await.0,
        403,
        "hijack delete"
    );
    // The owner refreshes with a newer timestamp.
    let refresh = signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "sandbox", ts + 10);
    assert_eq!(e.put(&refresh, &ent).await.0, 200, "refresh");
    assert_eq!(
        e.del(&phone, ACCT, "dev-1", ts + 10, &ent).await.0,
        409,
        "old ts"
    );
    assert_eq!(
        e.del(&phone, ACCT, "dev-1", ts + 20, &ent).await,
        (204, String::new())
    );
    assert_eq!(
        e.del(&phone, ACCT, "dev-1", ts + 30, &ent).await,
        (404, "device not registered\n".into())
    );
    // A register signed before the delete cannot be replayed to bring the device back.
    assert_eq!(e.put(&refresh, &ent).await.0, 409, "replay after delete");
    let fresh = signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "sandbox", ts + 40);
    assert_eq!(
        e.put(&fresh, &ent).await.0,
        200,
        "fresh register after delete"
    );
}

#[tokio::test]
async fn p3d_register_answer_is_gos_json() {
    let e = Env::new(PushConfig::default(), false);
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    let (code, body, headers) = e
        .request(
            Method::PUT,
            "/v1/push/devices/dev-1",
            r.to_json(),
            &[("authorization", format!("Bearer {ent}"))],
        )
        .await;
    assert_eq!(code, 200);
    assert_eq!(
        body,
        format!(
            "{{\"registered\":true,\"registeredAtMs\":{}}}\n",
            e.now_ms()
        )
    );
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers["cache-control"], "no-store");
}

#[tokio::test]
async fn p3d_register_rejects_bad_requests() {
    let e = Env::new(PushConfig::default(), false);
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let now = e.now_ms();
    let good = signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", now);
    let stale = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        now - 6 * 60 * 1000,
    );
    let future = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        now + 6 * 60 * 1000,
    );
    let mut bad_sig = good.clone();
    bad_sig.push_token = "ee".repeat(32); // signed over another token
    let mut other_acct = good.clone();
    other_acct.account_id = "acct_other".into();
    let mut mismatch = good.clone();
    mismatch.device_id = "dev-2".into();
    let bad_platform = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "windows",
        IOS_TOKEN,
        "production",
        now,
    );
    let bad_token = signed_reg(&phone, ACCT, "dev-1", "ios", "tok en", "production", now);
    let wrong_account = e.gate.ent("acct_else", "", &["client"]);
    let wrong_node = e.gate.ent(ACCT, &ident().node_id(), &["client"]);
    let cases = [
        (
            "stale ts",
            &stale,
            ent.as_str(),
            401,
            "timestamp outside allowed skew",
        ),
        (
            "future ts",
            &future,
            &ent,
            401,
            "timestamp outside allowed skew",
        ),
        ("bad signature", &bad_sig, &ent, 401, "bad signature"),
        (
            "no entitlement",
            &good,
            "",
            401,
            "relay entitlement required",
        ),
        // Signed over ACCT: the signature no longer verifies.
        ("account mismatch", &other_acct, &ent, 401, "bad signature"),
        (
            "path/body mismatch",
            &mismatch,
            &ent,
            400,
            "bad registration",
        ),
        ("bad platform", &bad_platform, &ent, 400, "bad registration"),
        (
            "bad token charset",
            &bad_token,
            &ent,
            400,
            "bad registration",
        ),
        (
            "wrong account ent",
            &good,
            &wrong_account,
            403,
            "entitlement account mismatch",
        ),
        (
            "wrong node ent",
            &good,
            &wrong_node,
            403,
            "entitlement node mismatch",
        ),
        (
            "expired entitlement",
            &good,
            "garbage.token.value",
            403,
            "invalid relay entitlement",
        ),
    ];
    for (name, r, ent, want, text) in cases {
        let (code, body) = e.put_raw("dev-1", r.to_json(), ent).await;
        assert_eq!(
            (code, body.as_str()),
            (want, format!("{text}\n").as_str()),
            "{name}"
        );
    }
    // Strict JSON: unknown, case-variant and duplicate members, trailing data, oversize bodies.
    let b = String::from_utf8(good.to_json()).unwrap();
    for (name, raw) in [
        (
            "unknown member",
            b.replacen(r#"{"deviceId""#, r#"{"body":"hello","deviceId""#, 1),
        ),
        (
            "case variant",
            b.replacen(r#""pushToken""#, r#""PushToken""#, 1),
        ),
        (
            "duplicate",
            b.replacen(
                r#"{"deviceId":"dev-1""#,
                r#"{"deviceId":"dev-1","deviceId":"dev-1""#,
                1,
            ),
        ),
        ("trailing", format!("{b}{{}}")),
        (
            "wrong type",
            b.replacen(
                &format!("\"ts\":{}", good.ts),
                &format!("\"ts\":\"{}\"", good.ts),
                1,
            ),
        ),
    ] {
        let (code, body) = e.put_raw("dev-1", raw.into_bytes(), &ent).await;
        assert_eq!((code, body.as_str()), (400, "malformed body\n"), "{name}");
    }
    let (code, body) = e.put_raw("dev-1", vec![b' '; 5 << 10], &ent).await;
    assert_eq!((code, body.as_str()), (413, "body too large\n"), "oversize");
    let (code, body) = e.put_raw("..", good.to_json(), &ent).await;
    assert_eq!(
        (code, body.as_str()),
        (400, "bad device id\n"),
        "bad device id"
    );
    // Key and proof lengths.
    let mut short_key = good.clone();
    short_key.sign_pub = b64(&[1u8; 31]);
    let mut long_proof = good.clone();
    long_proof.proof = "A".repeat(2 * 64 + 5);
    for r in [short_key, long_proof] {
        let (code, body) = e.put_raw("dev-1", r.to_json(), &ent).await;
        assert_eq!((code, body.as_str()), (400, "bad key or proof\n"));
    }
    assert_eq!(
        e.push.stats().registered,
        0,
        "a refused request registered a device"
    );
}

#[tokio::test]
async fn p3d_register_headers_must_agree_with_the_body() {
    let e = Env::new(PushConfig::default(), false);
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    let auth = ("authorization", format!("Bearer {ent}"));
    for h in [
        ("x-pen-timestamp", (r.ts + 1).to_string()),
        ("x-pen-signature", b64(&[7u8; 64])),
        ("x-pen-sign-pub", ident().sign_pub_b64()),
    ] {
        let (code, body, _) = e
            .request(
                Method::PUT,
                "/v1/push/devices/dev-1",
                r.to_json(),
                &[auth.clone(), h],
            )
            .await;
        assert_eq!((code, body.as_str()), (400, "header and body disagree\n"));
    }
    let agree = [
        auth.clone(),
        ("x-pen-timestamp", r.ts.to_string()),
        ("x-pen-signature", r.proof.clone()),
        ("x-pen-sign-pub", r.sign_pub.clone()),
    ];
    let (code, _, _) = e
        .request(Method::PUT, "/v1/push/devices/dev-1", r.to_json(), &agree)
        .await;
    assert_eq!(code, 200);
}

#[tokio::test]
async fn p3d_unregister_rejects_a_body_and_bad_headers() {
    let e = Env::new(PushConfig::default(), false);
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let ts = e.now_ms() + 1;
    let sig = b64(&phone
        .sign_ed25519(&push_unregister_message("dev-1", ACCT, ts))
        .unwrap());
    let headers = vec![
        ("authorization", format!("Bearer {ent}")),
        ("x-pen-account-id", ACCT.to_string()),
        ("x-pen-timestamp", ts.to_string()),
        ("x-pen-signature", sig),
        ("x-pen-sign-pub", phone.sign_pub_b64()),
    ];
    let (code, body, _) = e
        .request(
            Method::DELETE,
            "/v1/push/devices/dev-1",
            b"x".to_vec(),
            &headers,
        )
        .await;
    assert_eq!((code, body.as_str()), (413, "body too large\n"));
    for drop in 1..headers.len() {
        let mut h = headers.clone();
        h.remove(drop);
        let (code, body, _) = e
            .request(Method::DELETE, "/v1/push/devices/dev-1", Vec::new(), &h)
            .await;
        assert_eq!(
            (code, body.as_str()),
            (400, "bad unregister request\n"),
            "without {}",
            headers[drop].0
        );
    }
    let mut bad_ts = headers.clone();
    bad_ts[2].1 = format!(" {ts}");
    let (code, _, _) = e
        .request(
            Method::DELETE,
            "/v1/push/devices/dev-1",
            Vec::new(),
            &bad_ts,
        )
        .await;
    assert_eq!(code, 400, "a timestamp Go's ParseInt refuses");
    let (code, _, _) = e
        .request(
            Method::DELETE,
            "/v1/push/devices/dev-1",
            Vec::new(),
            &headers,
        )
        .await;
    assert_eq!(code, 204);
}

#[tokio::test]
async fn p3d_disabled_without_service_or_verifier() {
    let gate = FakeGate::new(false);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/push/notify")
        .body(Full::new(Bytes::from_static(b"{}")))
        .unwrap();
    let peer = crate::service::Peer {
        remote: ([127, 0, 0, 1], 1).into(),
        tls: false,
    };
    let resp = serve_push(None, &gate, req, peer).await;
    assert_eq!(resp.status(), 404, "push without a service");
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"not found\n");

    // A push service without an entitlement verifier refuses everything.
    let e = Env::new(PushConfig::default(), false);
    e.gate
        .configured
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let r = signed_reg(
        &ident(),
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    assert_eq!(
        e.put(&r, "x.y.z").await,
        (403, "relay entitlement verifier not configured\n".into())
    );
}

#[tokio::test]
async fn p3d_routing_methods_and_paths() {
    let e = Env::new(PushConfig::default(), false);
    let (code, body, h) = e
        .request(Method::GET, "/v1/push/notify", Vec::new(), &[])
        .await;
    assert_eq!((code, body.as_str()), (405, "method not allowed\n"));
    assert_eq!(h["allow"], "POST");
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["content-type"], "text/plain; charset=utf-8");
    assert_eq!(h["x-content-type-options"], "nosniff");
    let (code, _, h) = e
        .request(Method::POST, "/v1/push/devices/dev-1", Vec::new(), &[])
        .await;
    assert_eq!(code, 405);
    assert_eq!(h["allow"], "PUT, DELETE");
    for path in [
        "/v1/push/",
        "/v1/push/register",
        "/v1/push/notify/",
        "/v1/push/devicesX",
    ] {
        let (code, body, _) = e.request(Method::POST, path, Vec::new(), &[]).await;
        assert_eq!((code, body.as_str()), (404, "not found\n"), "{path}");
    }
    let (code, body, _) = e
        .request(Method::PUT, "/v1/push/devices/", Vec::new(), &[])
        .await;
    assert_eq!((code, body.as_str()), (400, "bad device id\n"));
    let (code, _, _) = e
        .request(Method::PUT, "/v1/push/devices/a%2Fb", Vec::new(), &[])
        .await;
    assert_eq!(
        code, 400,
        "an escaped slash decodes into the device id, which refuses it"
    );
    // Go routes the decoded path: an escaped device id is the plain one.
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    let (code, body, _) = e
        .request(
            Method::PUT,
            "/v1/push/devices/dev%2D1",
            r.to_json(),
            &[("authorization", format!("Bearer {ent}"))],
        )
        .await;
    assert_eq!(code, 200, "{body}");
}

#[tokio::test]
async fn p3d_register_source_rate_limit() {
    let e = Env::new(PushConfig::default(), false);
    // allowSource: 1/s, burst 20, before the body is read.
    for i in 0..20 {
        let (code, _) = e.put_raw("dev-1", b"{".to_vec(), "").await;
        assert_eq!(code, 400, "request {i}");
    }
    let (code, body, h) = e
        .request(Method::PUT, "/v1/push/devices/dev-1", Vec::new(), &[])
        .await;
    assert_eq!((code, body.as_str()), (429, "too many requests\n"));
    assert_eq!(h["retry-after"], "1");
    e.clock.advance(std::time::Duration::from_secs(1));
    assert_eq!(
        e.put_raw("dev-1", b"{".to_vec(), "").await.0,
        400,
        "a token refilled"
    );
}

#[tokio::test]
async fn p3d_entitlement_refusals() {
    let e = Env::new(PushConfig::default(), false);
    let phone = ident();
    let now = e.now_ms();
    let revoked = e.gate.ent(ACCT, "", &["client"]);
    e.gate.revoke(&revoked);
    let no_relay = e.gate.mint(ACCT, "", &["client"], false);
    let proxy_only = e.gate.ent(ACCT, "", &["proxy"]);
    let no_scopes = e.gate.ent(ACCT, "", &[]);
    let own_node = e.gate.ent(ACCT, &phone.node_id(), &["push:register"]);
    let cases = [
        (revoked.as_str(), 403, "relay entitlement revoked\n"),
        (&no_relay, 403, "relay disabled for entitlement\n"),
        (&proxy_only, 403, "entitlement scope denied\n"),
    ];
    for (i, (ent, code, text)) in cases.into_iter().enumerate() {
        let r = signed_reg(
            &phone,
            ACCT,
            "dev-1",
            "ios",
            IOS_TOKEN,
            "production",
            now + i as i64,
        );
        assert_eq!(e.put(&r, ent).await, (code, text.to_string()), "case {i}");
    }
    // Legacy tokens without scopes, and a phone token naming the signing node, may register.
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        now + 10,
    );
    assert_eq!(e.put(&r, &no_scopes).await.0, 200);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-2",
        "ios",
        IOS_TOKEN,
        "production",
        now + 11,
    );
    assert_eq!(e.put(&r, &own_node).await.0, 200);

    // Multi-tenant relays read explicit scopes only: "control" alone does not register.
    let m = Env::new(PushConfig::default(), true);
    let control = m.gate.ent(ACCT, "", &["control"]);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        m.now_ms(),
    );
    assert_eq!(
        m.put(&r, &control).await,
        (403, "entitlement scope denied\n".into())
    );
    let empty = m.gate.ent(ACCT, "", &[]);
    assert_eq!(
        m.put(&r, &empty).await.0,
        403,
        "no scopes is no scope when multi-tenant"
    );
    let client = m.gate.ent(ACCT, "", &["client"]);
    assert_eq!(m.put(&r, &client).await.0, 200);
}

#[tokio::test]
async fn p3d_capacity_bounds() {
    let e = Env::new(
        PushConfig {
            max_devices_per_account: 2,
            max_devices: 3,
            ..PushConfig::default()
        },
        false,
    );
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    for (i, want) in [200, 200, 409].into_iter().enumerate() {
        let r = signed_reg(
            &phone,
            ACCT,
            &format!("dev-{i}"),
            "ios",
            IOS_TOKEN,
            "production",
            e.now_ms(),
        );
        assert_eq!(e.put(&r, &ent).await.0, want, "device {i}");
    }
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-9",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    assert_eq!(
        e.put(&r, &ent).await.1,
        "too many devices for this account\n"
    );
    let ent2 = e.gate.ent("acct_two", "", &["client"]);
    for (i, want) in [200, 503].into_iter().enumerate() {
        let r = signed_reg(
            &phone,
            "acct_two",
            &format!("dev-{i}"),
            "ios",
            IOS_TOKEN,
            "production",
            e.now_ms(),
        );
        assert_eq!(e.put(&r, &ent2).await.0, want, "total cap device {i}");
    }
    let r = signed_reg(
        &phone,
        "acct_two",
        "dev-7",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    assert_eq!(e.put(&r, &ent2).await.1, "push registry unavailable\n");
}

#[tokio::test]
async fn p3d_requests_after_close_are_refused() {
    let e = Env::new(PushConfig::default(), false);
    let phone = ident();
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    e.push.close().await.unwrap();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-2",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    assert_eq!(
        e.put(&r, &ent).await,
        (503, "push registry unavailable\n".into())
    );
}
