use super::*;
use crate::pen::identity::{decode_b64url, verify_ed25519};
use crate::pen::wire::{ChannelTag, compiled_relays};
use crate::svc::login::tests::fake_http::{Answer, answer, serve};

fn phone() -> PenIdentity {
    PenIdentity::from_phone_noise_key([0x7a; 32]).expect("phone identity")
}

const TEST: RelayCredentialPolicy = RelayCredentialPolicy {
    channel: ChannelTag::Release,
    allow_loopback_http: true,
};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn canonical_messages_and_signatures_match_go() {
    // Go oracle (relayserver push_http.go PushRegisterMessage, the bytes the deleted Go phone client signed too, and an
    // Ed25519 signature by the vector 05 phone identity).
    let reg = push_register_message(
        "dev-1",
        "acct_1",
        "ios",
        "abcdef0123",
        "production",
        1767225600123,
    );
    assert_eq!(
        hex(&reg),
        "70656e2d707573682f31207265676973746572006465762d3100616363745f3100696f7300616263646566303132330070726f64756374696f6e0031373637323235363030313233"
    );
    assert_eq!(
        hex(&phone().sign_ed25519(&reg).unwrap()),
        "5ae833e046d49ccdf0ff154b29dd1134bef4502feb745b8cdb7e17ff4a7655acec55f0f8a5a3c074fe413b273c8b7189ff3ea967970415e1a075c9d2a3477809"
    );
    let unreg = push_unregister_message("dev-1", "acct_1", 1767225600123);
    assert_eq!(
        hex(&unreg),
        "70656e2d707573682f3120756e7265676973746572006465762d3100616363745f310031373637323235363030313233"
    );
    assert_eq!(
        hex(&phone().sign_ed25519(&unreg).unwrap()),
        "78927fef6c6b810653972ef1a49e8f39481af5cfc427dbdf2bf0906ee5adaec580a230047e37dccfca368fb1f747e7736175a2224a10044771c6c8a891eb5401"
    );
}

#[test]
fn the_push_clock_never_repeats_or_goes_back() {
    assert_eq!(next_push_ts_ms(100, 200), 200);
    assert_eq!(
        next_push_ts_ms(200, 200),
        201,
        "the same millisecond moves on by one"
    );
    assert_eq!(
        next_push_ts_ms(500, 300),
        501,
        "a clock that went back moves on from the last one"
    );
    let mut last = 0;
    for _ in 0..2000 {
        let ts = push_ts_ms();
        assert!(ts > last, "{ts} after {last}");
        last = ts;
    }
}

#[test]
fn device_ids_and_base_urls_follow_go() {
    assert!(valid_push_device_id("phone-1.a_B"));
    for bad in ["", "a..b", "a/b", "a b", &"x".repeat(129)] {
        assert!(!valid_push_device_id(bad), "{bad}");
    }
    assert!(push_base_url("https://relay.example/").is_ok());
    assert!(push_base_url("http://127.0.0.1:9").is_ok());
    assert!(push_base_url("http://localhost:9").is_ok());
    for bad in [
        "http://relay.example",
        "ftp://x",
        "https://",
        "x",
        "https://r/?a=1",
    ] {
        assert_eq!(
            push_base_url(bad).unwrap_err(),
            PushError::InvalidBaseUrl,
            "{bad}"
        );
    }
}

#[test]
fn a_credential_goes_only_to_an_approved_relay() {
    let release = compiled_relays(ChannelTag::Release);
    let listed = Url::parse(&release[0]).unwrap();
    let prod = RelayCredentialPolicy::production(ChannelTag::Release);
    assert!(prod.approves(&listed), "{listed}");
    assert!(!prod.approves(&Url::parse("https://evil.example").unwrap()));
    assert!(!prod.approves(&Url::parse("http://127.0.0.1:9").unwrap()));
    let mut with_user = listed.clone();
    with_user.set_username("u").unwrap();
    assert!(!prod.approves(&with_user));
    assert!(TEST.approves(&Url::parse("http://127.0.0.1:9").unwrap()));
    assert!(TEST.approves(&Url::parse("http://[::1]:9").unwrap()));
    assert!(!TEST.approves(&Url::parse("http://10.0.0.1:9").unwrap()));
    assert!(
        !RelayCredentialPolicy {
            allow_loopback_http: false,
            ..TEST
        }
        .approves(&Url::parse("http://127.0.0.1:9").unwrap())
    );
}

#[tokio::test]
async fn a_registration_is_signed_and_shaped_like_go() {
    let id = phone();
    let srv = serve(vec![answer(
        200,
        r#"{"registered":true,"registeredAtMs":77}"#,
    )])
    .await;
    let reg = register_push_device(
        &id,
        &format!("{}/", srv.url),
        "acct_1",
        "dev-1",
        "ios",
        "TOKEN123",
        "",
        "ENT-SENTINEL",
        Duration::from_secs(5),
        &TEST,
    )
    .await
    .expect("register");
    assert_eq!(
        reg,
        PushRegistration {
            device_id: "dev-1".into(),
            status_code: 200,
            registered: true,
            registered_at_ms: 77
        }
    );
    let seen = srv.seen(0);
    assert!(
        seen.head.starts_with("PUT /v1/push/devices/dev-1 HTTP/1.1"),
        "{}",
        seen.head
    );
    assert_eq!(
        seen.header("authorization").as_deref(),
        Some("Bearer ENT-SENTINEL")
    );
    assert_eq!(
        seen.header("content-type").as_deref(),
        Some("application/json")
    );
    let body = seen.json();
    let ts = body["ts"].as_i64().unwrap();
    assert_eq!(seen.header("x-pen-timestamp"), Some(ts.to_string()));
    assert_eq!(body["environment"], "production");
    assert_eq!(body["pushToken"], "TOKEN123");
    assert_eq!(body["signPub"], id.sign_pub_b64());
    assert_eq!(body["noisePub"], id.noise_pub_b64());
    assert_eq!(
        seen.header("x-pen-signature").as_deref(),
        body["proof"].as_str()
    );
    assert_eq!(seen.header("x-pen-sign-pub"), Some(id.sign_pub_b64()));
    let sig = decode_b64url(body["proof"].as_str().unwrap()).unwrap();
    verify_ed25519(
        id.sign_pub(),
        &push_register_message("dev-1", "acct_1", "ios", "TOKEN123", "production", ts),
        &sig,
    )
    .expect("register proof");
}

#[tokio::test]
async fn registration_answers_follow_go() {
    let id = phone();
    let srv = serve(vec![
        answer(201, ""),
        answer(200, r#"{"registered":false}"#),
        answer(204, ""),
        answer(200, "not json"),
    ])
    .await;
    let reg = || {
        register_push_device(
            &id,
            &srv.url,
            "acct_1",
            "d",
            "android",
            "t",
            "sandbox",
            "",
            Duration::from_secs(5),
            &TEST,
        )
    };
    let a = reg().await.unwrap();
    assert!(a.registered && a.status_code == 201 && a.registered_at_ms > 0);
    assert!(
        !reg().await.unwrap().registered,
        "an explicit registered:false on a 200 stands"
    );
    assert!(reg().await.unwrap().registered);
    assert!(
        reg().await.unwrap().registered,
        "an unreadable 2xx body keeps the default"
    );
    assert!(
        srv.seen(0).header("authorization").is_none(),
        "no entitlement, no bearer"
    );
}

#[tokio::test]
async fn errors_keep_only_the_status_and_redirects_are_not_followed() {
    let id = phone();
    let leaky = "Authorization: Bearer ENT-SENTINEL token TOKEN-SENTINEL";
    let srv = serve(vec![
        answer(403, leaky),
        Answer {
            status: 302,
            headers: vec![("Location".into(), "http://127.0.0.1:1/steal".into())],
            body: leaky.into(),
        },
        answer(500, leaky),
        answer(404, leaky),
    ])
    .await;
    let e1 = register_push_device(
        &id,
        &srv.url,
        "acct_1",
        "d",
        "ios",
        "TOKEN-SENTINEL",
        "",
        "ENT-SENTINEL",
        Duration::from_secs(5),
        &TEST,
    )
    .await
    .unwrap_err();
    assert_eq!(
        e1,
        PushError::Answered {
            op: "register",
            status: 403
        }
    );
    let e2 = register_push_device(
        &id,
        &srv.url,
        "acct_1",
        "d",
        "ios",
        "TOKEN-SENTINEL",
        "",
        "ENT-SENTINEL",
        Duration::from_secs(5),
        &TEST,
    )
    .await
    .unwrap_err();
    assert_eq!(e2, PushError::Redirect { op: "register" });
    let e3 = unregister_push_device(
        &id,
        &srv.url,
        "acct_1",
        "d",
        "ENT-SENTINEL",
        Duration::from_secs(5),
        &TEST,
    )
    .await
    .unwrap_err();
    assert_eq!(
        e3,
        PushError::Answered {
            op: "unregister",
            status: 500
        }
    );
    unregister_push_device(
        &id,
        &srv.url,
        "acct_1",
        "d",
        "",
        Duration::from_secs(5),
        &TEST,
    )
    .await
    .expect("404 is already removed");
    for e in [e1, e2, e3] {
        let text = format!("{e} {e:?}");
        assert!(!text.contains("SENTINEL"), "{text}");
    }
    assert_eq!(srv.connection_count(), 4, "the redirect was not followed");
    let del = srv.seen(2);
    assert!(
        del.head.starts_with("DELETE /v1/push/devices/d HTTP/1.1"),
        "{}",
        del.head
    );
    assert_eq!(del.header("x-pen-account-id").as_deref(), Some("acct_1"));
    let ts: i64 = del.header("x-pen-timestamp").unwrap().parse().unwrap();
    let sig = decode_b64url(&del.header("x-pen-signature").unwrap()).unwrap();
    verify_ed25519(
        id.sign_pub(),
        &push_unregister_message("d", "acct_1", ts),
        &sig,
    )
    .expect("unregister proof");
}

#[tokio::test]
async fn an_entitlement_never_goes_to_an_unapproved_relay() {
    let id = phone();
    let srv = serve(vec![answer(200, "")]).await;
    let prod = RelayCredentialPolicy::production(ChannelTag::Release);
    let e = register_push_device(
        &id,
        &srv.url,
        "acct_1",
        "d",
        "ios",
        "t",
        "",
        "ENT",
        Duration::from_secs(5),
        &prod,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PushError::OriginNotApproved);
    let e = unregister_push_device(
        &id,
        &srv.url,
        "acct_1",
        "d",
        "ENT",
        Duration::from_secs(5),
        &prod,
    )
    .await
    .unwrap_err();
    assert_eq!(e, PushError::OriginNotApproved);
    assert_eq!(srv.connection_count(), 0, "refused before any connection");
}

#[tokio::test]
async fn invalid_inputs_are_refused_before_any_request() {
    let id = phone();
    let srv = serve(vec![]).await;
    let r = |acct: &'static str,
             dev: &'static str,
             plat: &'static str,
             tok: String,
             env: &'static str| {
        let url = srv.url.clone();
        let id = &id;
        async move {
            register_push_device(
                id,
                &url,
                acct,
                dev,
                plat,
                &tok,
                env,
                "",
                Duration::from_secs(1),
                &TEST,
            )
            .await
        }
    };
    assert_eq!(
        r("..", "d", "ios", "t".into(), "").await.unwrap_err(),
        PushError::InvalidAccountId
    );
    assert_eq!(
        r("a", "d/x", "ios", "t".into(), "").await.unwrap_err(),
        PushError::InvalidDeviceId
    );
    assert_eq!(
        r("a", "d", "web", "t".into(), "").await.unwrap_err(),
        PushError::UnsupportedPlatform
    );
    assert_eq!(
        r("a", "d", "ios", String::new(), "").await.unwrap_err(),
        PushError::InvalidToken
    );
    assert_eq!(
        r("a", "d", "ios", "t".repeat(513), "").await.unwrap_err(),
        PushError::InvalidToken
    );
    assert_eq!(
        r("a", "d", "ios", "t".into(), "staging").await.unwrap_err(),
        PushError::InvalidEnvironment
    );
    assert_eq!(srv.connection_count(), 0);
}

#[test]
fn silent_badge_sync_is_strict_like_go() {
    let b = SilentBadgeSync::new("acct_1", 3, 2, 7, 1767225600123).unwrap();
    assert_eq!(
        b.encode().unwrap(),
        r#"{"accountId":"acct_1","unreadCount":3,"needsYouCount":2,"seq":7,"sentAtMs":1767225600123,"silent":true}"#
    );
    assert_eq!(b.total_count(), 5);
    assert_eq!(
        SilentBadgeSync::parse(b.encode().unwrap().as_bytes()).unwrap(),
        b
    );
    let ok = r#"{"accountId":"acct_1","unreadCount":3,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true}"#;
    assert!(SilentBadgeSync::parse(ok.as_bytes()).is_ok());
    for (bad, want) in [
        (
            r#"{"accountId":"acct_1","unreadCount":3,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true,"x":1}"#,
            BadgeSyncError::Malformed,
        ),
        (
            r#"{"accountId":"acct_1","accountId":"b","unreadCount":3,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true}"#,
            BadgeSyncError::Malformed,
        ),
        (
            r#"{"accountId":"acct_1","unreadCount":3,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true} {}"#,
            BadgeSyncError::Malformed,
        ),
        (
            r#"{"accountId":"acct_1","unreadCount":3.5,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true}"#,
            BadgeSyncError::Malformed,
        ),
        (
            r#"{"accountId":"..","unreadCount":3,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true}"#,
            BadgeSyncError::AccountId,
        ),
        (
            r#"{"accountId":"a","unreadCount":-1,"needsYouCount":2,"seq":7,"sentAtMs":1,"silent":true}"#,
            BadgeSyncError::Unread,
        ),
        (
            r#"{"accountId":"a","unreadCount":1,"needsYouCount":1000001,"seq":7,"sentAtMs":1,"silent":true}"#,
            BadgeSyncError::NeedsYou,
        ),
        (
            r#"{"accountId":"a","unreadCount":1,"needsYouCount":1,"seq":-1,"sentAtMs":1,"silent":true}"#,
            BadgeSyncError::Seq,
        ),
        (
            r#"{"accountId":"a","unreadCount":1,"needsYouCount":1,"seq":1,"sentAtMs":0,"silent":true}"#,
            BadgeSyncError::SentAt,
        ),
        (
            r#"{"accountId":"a","unreadCount":1,"needsYouCount":1,"seq":1,"sentAtMs":1,"silent":false}"#,
            BadgeSyncError::NotSilent,
        ),
        ("", BadgeSyncError::Size),
    ] {
        assert_eq!(
            SilentBadgeSync::parse(bad.as_bytes()).unwrap_err(),
            want,
            "{bad}"
        );
    }
    assert_eq!(
        SilentBadgeSync::parse(&vec![b' '; MAX_BADGE_SYNC_BYTES + 1]).unwrap_err(),
        BadgeSyncError::Size
    );
}

#[test]
fn a_positional_badge_sync_is_refused() {
    assert_eq!(
        SilentBadgeSync::parse(br#"["acct_1",3,2,7,1767225600123,true]"#).unwrap_err(),
        BadgeSyncError::Malformed
    );
}

#[test]
fn no_policy_sends_a_credential_to_an_unlisted_https_relay() {
    let evil = Url::parse("https://evil.example").unwrap();
    for channel in [ChannelTag::Release, ChannelTag::Dev] {
        for allow_loopback_http in [false, true] {
            let p = RelayCredentialPolicy {
                channel,
                allow_loopback_http,
            };
            assert!(!p.approves(&evil), "{p:?}");
        }
    }
}
