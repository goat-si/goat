//! Ports `push_apns_test.go` and the APNs cases of `push_dismiss_test.go`, against an in-process HTTP/2 gateway on
//! loopback.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, Ed25519KeyPair, KeyPair as _};
use serde_json::json;
use zeroize::Zeroizing;

use super::*;
use crate::extensions::push::jwt::test_gateway::{
    Alpn, Gateway, Reply, Seen, TestClock, assert_no_secret, decode_segment, responder,
};
use crate::extensions::push::jwt::test_keys::RSA_2048_PKCS8;
use crate::extensions::push::provider::{
    PUSH_ENV_PRODUCTION, PUSH_ENV_SANDBOX, PUSH_KIND_BOT_REPLY, PUSH_KIND_DISMISS,
    PUSH_KIND_NEEDS_YOU, PUSH_KIND_TURN_FAILED, PUSH_PLATFORM_IOS,
};

type Mutation = fn(&mut PushMessage);
type ConfigEdit = Box<dyn Fn(&mut ApnsConfig)>;

const KEY_ID: &str = "KEY1234567";
const TEAM_ID: &str = "TEAM123456";
const TOPIC: &str = "si.goat.app";
const TOKEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

pub(crate) fn pem(label: &str, der: &[u8]) -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap());
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out.into_bytes()
}

/// A fresh P-256 key: its PKCS#8 PEM and its uncompressed public key.
fn p256_key() -> (Vec<u8>, Vec<u8>) {
    let rng = SystemRandom::new();
    let doc =
        EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(
        &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        doc.as_ref(),
        &rng,
    )
    .unwrap();
    (
        pem("PRIVATE KEY", doc.as_ref()),
        pair.public_key().as_ref().to_vec(),
    )
}

fn message() -> PushMessage {
    PushMessage {
        kind: PUSH_KIND_BOT_REPLY.into(),
        event_id: "evt-123".into(),
        title: "GOAT".into(),
        body: "A bot replied".into(),
        badge: Some(3),
        ttl: Duration::from_secs(3600),
        collapse_id: "thread-1".into(),
        ..PushMessage::default()
    }
}

fn target(env: &str, token: &str) -> PushTarget {
    PushTarget {
        platform: PUSH_PLATFORM_IOS.into(),
        environment: env.into(),
        token: token.into(),
    }
}

struct Fixture {
    public_key: Vec<u8>,
    clock: Arc<TestClock>,
    gw: Gateway,
    provider: ApnsProvider,
}

impl Fixture {
    async fn new(respond: impl Fn(&Seen, usize) -> Reply + Send + Sync + 'static) -> Fixture {
        let (key_pem, public_key) = p256_key();
        let clock = TestClock::new();
        let gw = Gateway::start(Alpn::H2, responder(respond)).await;
        let client = PushHttpClient::with_roots(gw.roots.clone());
        let provider = ApnsProvider::new(ApnsConfig {
            key_pem: Zeroizing::new(key_pem),
            key_id: KEY_ID.into(),
            team_id: TEAM_ID.into(),
            topic: TOPIC.into(),
            production_url: format!("{}/prod", gw.url),
            sandbox_url: format!("{}/sandbox", gw.url),
            http_client: Some(client),
            clock: Some(clock.clone()),
        })
        .expect("ApnsProvider::new");
        Fixture {
            public_key,
            clock,
            gw,
            provider,
        }
    }

    async fn ok() -> Fixture {
        Fixture::new(|_, _| Reply::status(200)).await
    }

    async fn send(&self, env: &str, m: &PushMessage) -> Delivery {
        self.provider.deliver(&target(env, TOKEN), m).await
    }

    /// Verifies an ES256 provider token and returns its header and claims (`apnsVerifyJWT`).
    fn verify_jwt(&self, auth: &str) -> (serde_json::Value, serde_json::Value) {
        let tok = auth
            .strip_prefix("bearer ")
            .expect("authorization header is a bearer token");
        let parts: Vec<&str> = tok.split('.').collect();
        assert_eq!(parts.len(), 3, "provider token parts");
        let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(parts[2])
            .expect("signature is base64url");
        assert_eq!(sig.len(), 64, "signature is 64 raw bytes");
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &self.public_key)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
            .expect("provider token signature verifies");
        (decode_segment(parts[0]), decode_segment(parts[1]))
    }
}

fn base_config(key_pem: Vec<u8>) -> ApnsConfig {
    ApnsConfig {
        key_pem: Zeroizing::new(key_pem),
        key_id: KEY_ID.into(),
        team_id: TEAM_ID.into(),
        topic: TOPIC.into(),
        ..ApnsConfig::default()
    }
}

#[tokio::test]
async fn p3d_apns_send_delivers_signed_http2_request() {
    let fx = Fixture::ok().await;
    assert_eq!(
        fx.send(PUSH_ENV_PRODUCTION, &message()).await,
        Delivery::Delivered
    );
    let reqs = fx.gw.seen();
    assert_eq!(reqs.len(), 1);
    let r = &reqs[0];
    assert_eq!(r.version, hyper::Version::HTTP_2);
    assert_eq!(r.method, "POST");
    assert_eq!(r.path, format!("/prod/3/device/{TOKEN}"));
    let expiration = (fx.clock.unix() + 3600).to_string();
    for (k, v) in [
        ("apns-topic", TOPIC),
        ("apns-push-type", "alert"),
        ("apns-priority", "10"),
        ("apns-expiration", expiration.as_str()),
        ("apns-collapse-id", "thread-1"),
        ("content-type", "application/json"),
    ] {
        assert_eq!(r.header(k), v, "header {k}");
    }
    let (header, claims) = fx.verify_jwt(&r.header("authorization"));
    assert_eq!(header, json!({"alg": "ES256", "kid": KEY_ID}));
    assert_eq!(claims, json!({"iss": TEAM_ID, "iat": fx.clock.unix()}));
    assert_eq!(
        r.json(),
        json!({
            "aps": {
                "alert": {"title": "GOAT", "body": "A bot replied"},
                "sound": "default",
                "badge": 3,
                "interruption-level": "active",
                "mutable-content": 1,
            },
            "v": 1,
            "kind": PUSH_KIND_BOT_REPLY,
            "eventId": "evt-123",
        })
    );
    // Go's field order and escapes, byte for byte. mutable-content is ours: Go's relay has no extension to wake.
    assert_eq!(
        String::from_utf8(r.body.clone()).unwrap(),
        r#"{"aps":{"alert":{"title":"GOAT","body":"A bot replied"},"sound":"default","badge":3,"interruption-level":"active","mutable-content":1},"v":1,"kind":"bot_reply","eventId":"evt-123"}"#
    );
}

#[tokio::test]
async fn p3d_apns_omits_badge_and_collapse_id_when_unset() {
    let fx = Fixture::ok().await;
    let mut m = message();
    m.badge = None;
    m.collapse_id.clear();
    m.kind = PUSH_KIND_NEEDS_YOU.into();
    assert_eq!(fx.send(PUSH_ENV_PRODUCTION, &m).await, Delivery::Delivered);
    let r = &fx.gw.seen()[0];
    assert!(r.headers.get("apns-collapse-id").is_none());
    let body = r.json();
    assert!(body["aps"].get("badge").is_none(), "{body}");
    assert_eq!(body["kind"], PUSH_KIND_NEEDS_YOU);
}

#[tokio::test]
async fn p3d_apns_routes_sandbox_and_production() {
    let fx = Fixture::ok().await;
    for env in [PUSH_ENV_SANDBOX, PUSH_ENV_PRODUCTION, ""] {
        assert_eq!(fx.send(env, &message()).await, Delivery::Delivered, "{env}");
    }
    let paths: Vec<String> = fx.gw.seen().into_iter().map(|s| s.path).collect();
    assert_eq!(
        paths,
        vec![
            format!("/sandbox/3/device/{TOKEN}"),
            format!("/prod/3/device/{TOKEN}"),
            format!("/prod/3/device/{TOKEN}"),
        ]
    );
}

#[tokio::test]
async fn p3d_apns_gateway_outcomes() {
    let cases: &[(u16, &str, PushOutcome, &str)] = &[
        (
            410,
            r#"{"reason":"Unregistered","timestamp":1800000000000}"#,
            PushOutcome::TokenGone,
            "apns: status 410 Unregistered",
        ),
        (
            400,
            r#"{"reason":"BadDeviceToken"}"#,
            PushOutcome::TokenGone,
            "apns: status 400 BadDeviceToken",
        ),
        (
            400,
            r#"{"reason":"Unregistered"}"#,
            PushOutcome::TokenGone,
            "apns: status 400 Unregistered",
        ),
        // A wrong PEN_APNS_TOPIC is a relay misconfiguration, not a dead token: keep the registration.
        (
            400,
            r#"{"reason":"DeviceTokenNotForTopic"}"#,
            PushOutcome::Failed,
            "apns: status 400 DeviceTokenNotForTopic",
        ),
        (
            400,
            r#"{"reason":"BadTopic"}"#,
            PushOutcome::Failed,
            "apns: status 400 BadTopic",
        ),
        (
            403,
            r#"{"reason":"TopicDisallowed"}"#,
            PushOutcome::Failed,
            "apns: status 403 TopicDisallowed",
        ),
        (
            429,
            r#"{"reason":"TooManyRequests"}"#,
            PushOutcome::Failed,
            "apns: status 429 TooManyRequests",
        ),
        (
            500,
            r#"{"reason":"InternalServerError"}"#,
            PushOutcome::Failed,
            "apns: status 500 InternalServerError",
        ),
        (503, "", PushOutcome::Failed, "apns: status 503 unknown"),
        (
            410,
            "not json",
            PushOutcome::TokenGone,
            "apns: status 410 unknown",
        ),
    ];
    for &(status, body, want, text) in cases {
        let body = body.to_string();
        let fx = Fixture::new(move |_, _| Reply::body(status, body.clone())).await;
        let got = fx.send(PUSH_ENV_PRODUCTION, &message()).await;
        assert_eq!(got.outcome(), want, "{status}");
        assert_eq!(got.error().map(|e| e.0.as_str()), Some(text), "{status}");
        assert_eq!(fx.gw.seen().len(), 1, "{status}: one request");
    }
}

#[tokio::test]
async fn p3d_apns_expired_provider_token_refreshes_and_retries_once() {
    let fx = Fixture::new(|_, n| {
        if n == 0 {
            Reply::body(403, r#"{"reason":"ExpiredProviderToken"}"#)
        } else {
            Reply::status(200)
        }
    })
    .await;
    assert_eq!(
        fx.send(PUSH_ENV_PRODUCTION, &message()).await,
        Delivery::Delivered
    );
    let reqs = fx.gw.seen();
    assert_eq!(reqs.len(), 2);
    let (first, second) = (
        reqs[0].header("authorization"),
        reqs[1].header("authorization"),
    );
    assert_ne!(first, second, "retry reused the rejected provider token");
    fx.verify_jwt(&second);
    // The refreshed token is cached for the next send.
    assert_eq!(
        fx.send(PUSH_ENV_PRODUCTION, &message()).await,
        Delivery::Delivered
    );
    assert_eq!(fx.gw.seen()[2].header("authorization"), second);
}

#[tokio::test]
async fn p3d_apns_invalid_provider_token_retries_only_once() {
    let fx = Fixture::new(|_, _| Reply::body(403, r#"{"reason":"InvalidProviderToken"}"#)).await;
    let got = fx.send(PUSH_ENV_PRODUCTION, &message()).await;
    assert_eq!(
        got,
        Delivery::failed("apns: status 403 InvalidProviderToken")
    );
    assert_eq!(fx.gw.seen().len(), 2, "exactly one retry");
}

#[tokio::test]
async fn p3d_apns_provider_token_cached_and_rotated() {
    let fx = Fixture::ok().await;
    for _ in 0..3 {
        assert_eq!(
            fx.send(PUSH_ENV_PRODUCTION, &message()).await,
            Delivery::Delivered
        );
    }
    fx.clock.advance(Duration::from_secs(44 * 60));
    assert_eq!(
        fx.send(PUSH_ENV_PRODUCTION, &message()).await,
        Delivery::Delivered
    );
    let reqs = fx.gw.seen();
    let first = reqs[0].header("authorization");
    for (i, r) in reqs.iter().enumerate() {
        assert_eq!(
            r.header("authorization"),
            first,
            "request {i} re-signed before 45 minutes"
        );
    }
    fx.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(
        fx.send(PUSH_ENV_PRODUCTION, &message()).await,
        Delivery::Delivered
    );
    let last = fx.gw.seen()[reqs.len()].header("authorization");
    assert_ne!(
        last, first,
        "a provider token older than 45 minutes was reused"
    );
    let (_, claims) = fx.verify_jwt(&last);
    assert_eq!(claims["iat"], fx.clock.unix());
}

#[tokio::test]
async fn p3d_apns_invalidate_drops_only_the_rejected_token() {
    let fx = Fixture::ok().await;
    let old = fx.provider.provider_token().unwrap();
    fx.provider.invalidate(&old);
    let fresh = fx.provider.provider_token().unwrap();
    assert_ne!(fresh, old);
    // A second sender that saw the same rejection must not throw the replacement away.
    fx.provider.invalidate(&old);
    assert_eq!(fx.provider.provider_token().unwrap(), fresh);
}

#[tokio::test]
async fn p3d_apns_redirect_is_not_followed() {
    let target_gw = Gateway::counting().await;
    let location = format!("{}/3/device/{TOKEN}", target_gw.url);
    let fx = Fixture::new(move |_, _| Reply::status(302).header("location", &location)).await;
    let got = fx.send(PUSH_ENV_PRODUCTION, &message()).await;
    assert_eq!(got, Delivery::failed("apns: status 302 unknown"));
    assert_eq!(target_gw.seen().len(), 0, "redirect target got a request");
}

#[tokio::test]
async fn p3d_apns_defaults_to_apple_gateways() {
    let (key, _) = p256_key();
    let p = ApnsProvider::new(base_config(key)).unwrap();
    assert_eq!(p.production_url(), APNS_DEFAULT_PRODUCTION_URL);
    assert_eq!(p.sandbox_url(), APNS_DEFAULT_SANDBOX_URL);
    assert_eq!(APNS_DEFAULT_PRODUCTION_URL, "https://api.push.apple.com");
    assert_eq!(
        APNS_DEFAULT_SANDBOX_URL,
        "https://api.sandbox.push.apple.com"
    );
}

#[tokio::test]
async fn p3d_apns_malformed_device_token_is_gone_without_network() {
    let fx = Fixture::ok().await;
    let long = "a".repeat(201);
    for tok in ["", "xyz", "../../3/device/abc", "abcd ef", long.as_str()] {
        let got = fx
            .provider
            .deliver(&target(PUSH_ENV_PRODUCTION, tok), &message())
            .await;
        assert_eq!(
            got,
            Delivery::gone("apns: device token is not 1-200 hex characters"),
            "{} bytes",
            tok.len()
        );
    }
    assert_eq!(fx.gw.seen().len(), 0);
}

#[tokio::test]
async fn p3d_apns_invalid_message_fails_without_network() {
    let fx = Fixture::ok().await;
    let cases: Vec<(Mutation, &str)> = vec![
        (|m| m.kind = "other".into(), "apns: unknown push kind"),
        (|m| m.ttl = Duration::ZERO, "apns: ttl must be positive"),
        (
            |m| m.collapse_id = "c".repeat(65),
            "apns: collapse id longer than 64 bytes",
        ),
        (|m| m.badge = Some(-1), "apns: badge out of range"),
        (|m| m.body = "b".repeat(5000), "apns: alert text too long"),
        (
            |m| m.thread_id = "t".repeat(5000),
            "apns: payload larger than 4096 bytes",
        ),
    ];
    for (mutate, text) in cases {
        let mut m = message();
        mutate(&mut m);
        assert_eq!(
            fx.send(PUSH_ENV_PRODUCTION, &m).await,
            Delivery::failed(text)
        );
    }
    assert_eq!(fx.gw.seen().len(), 0);
}

#[tokio::test]
async fn p3d_apns_send_is_cancelled_by_dropping_its_future() {
    // Go's TestAPNsHonorsCanceledContext: a caller cancels by dropping the send.
    let fx = Fixture::new(|_, n| {
        if n == 0 {
            Reply::status(200).delayed(Duration::from_secs(10))
        } else {
            Reply::status(200)
        }
    })
    .await;
    let t = target(PUSH_ENV_PRODUCTION, TOKEN);
    let m = message();
    // Drop the send only once the gateway holds its request, so a loaded machine cannot drop it earlier.
    let mut pending = fx.provider.send(&t, &m);
    let waited = tokio::time::timeout(Duration::from_secs(10), async {
        while fx.gw.seen().is_empty() {
            tokio::select! {
                done = &mut pending => panic!("the send finished early: {done:?}"),
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    })
    .await;
    assert!(waited.is_ok(), "the gateway never saw the request");
    drop(pending);
    // The provider is still usable afterwards.
    assert_eq!(fx.provider.send(&t, &m).await, Ok(PushOutcome::Delivered));
}

#[tokio::test]
async fn p3d_apns_errors_never_contain_device_token_or_jwt() {
    // A gateway that echoes the token in its reason must not get it into the error.
    let echo = Fixture::new(|_, _| Reply::body(500, format!(r#"{{"reason":"{TOKEN}"}}"#))).await;
    let got = echo.send(PUSH_ENV_PRODUCTION, &message()).await;
    assert_eq!(got.outcome(), PushOutcome::Failed);
    let auth = echo.gw.seen()[0].header("authorization");
    let jwt = auth.trim_start_matches("bearer ");
    assert_no_secret(&got.error().unwrap().0, &[TOKEN, jwt]);

    let gone = Fixture::new(|_, _| Reply::body(410, r#"{"reason":"Unregistered"}"#)).await;
    let got = gone.send(PUSH_ENV_PRODUCTION, &message()).await;
    assert_no_secret(&got.error().unwrap().0, &[TOKEN]);

    // A transport failure: the request URL (which holds the token) must not reach the error.
    let down = Fixture::ok().await;
    down.gw.close();
    let got = down.send(PUSH_ENV_PRODUCTION, &message()).await;
    assert_eq!(got.outcome(), PushOutcome::Failed);
    let text = &got.error().unwrap().0;
    assert!(text.starts_with("apns: request failed: "), "{text}");
    assert_no_secret(text, &[TOKEN, "/3/device/"]);
}

/// The P-256 key of a ring PKCS#8 document rewrapped without the optional public key (Go accepts it; ring cannot
/// sign without it).
fn p256_without_public_key() -> Vec<u8> {
    let rng = SystemRandom::new();
    let doc =
        EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let d = doc.as_ref();
    let at = d
        .windows(5)
        .position(|w| w == [0x02, 0x01, 0x01, 0x04, 0x20])
        .unwrap();
    let scalar = &d[at + 5..at + 37];
    let mut ec = vec![0x30, 0x25, 0x02, 0x01, 0x01, 0x04, 0x20];
    ec.extend_from_slice(scalar);
    let alg = [
        0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86,
        0x48, 0xce, 0x3d, 0x03, 0x01, 0x07,
    ];
    let mut body = vec![0x02, 0x01, 0x00];
    body.extend_from_slice(&alg);
    body.push(0x04);
    body.push(ec.len() as u8);
    body.extend_from_slice(&ec);
    let mut der = vec![0x30, body.len() as u8];
    der.extend_from_slice(&body);
    pem("PRIVATE KEY", &der)
}

#[test]
fn p3d_new_apns_provider_rejects_bad_config() {
    let (good, _) = p256_key();
    assert!(ApnsProvider::new(base_config(good.clone())).is_ok());
    let rng = SystemRandom::new();
    let p384 =
        EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P384_SHA384_FIXED_SIGNING, &rng).unwrap();
    let ed = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let p256_der = {
        let mut r: &[u8] = &good;
        rustls_pki_types::pem::from_buf(&mut r).unwrap().unwrap().1
    };
    let ids = "key id must be 1-64 ASCII letters or digits";
    let cases: Vec<(&str, ConfigEdit, String)> = vec![
        (
            "empty key id",
            Box::new(|c| c.key_id.clear()),
            format!("apns: {ids}"),
        ),
        (
            "key id with dash",
            Box::new(|c| c.key_id = "KEY-123".into()),
            format!("apns: {ids}"),
        ),
        (
            "long team id",
            Box::new(|c| c.team_id = "T".repeat(65)),
            "apns: team id must be 1-64 ASCII letters or digits".into(),
        ),
        (
            "empty topic",
            Box::new(|c| c.topic.clear()),
            "apns: topic must be 1-255 printable ASCII characters without spaces".into(),
        ),
        (
            "topic with space",
            Box::new(|c| c.topic = "si.goat app".into()),
            "apns: topic must be 1-255 printable ASCII characters without spaces".into(),
        ),
        (
            "no pem",
            Box::new(|c| c.key_pem = Zeroizing::new(b"not a key".to_vec())),
            "apns: signing key must be a PEM PRIVATE KEY (.p8)".into(),
        ),
        (
            "sec1 pem",
            Box::new(move |c| c.key_pem = Zeroizing::new(pem("EC PRIVATE KEY", &p256_der))),
            "apns: signing key must be a PEM PRIVATE KEY (.p8)".into(),
        ),
        (
            "p384 key",
            Box::new(move |c| c.key_pem = Zeroizing::new(pem("PRIVATE KEY", p384.as_ref()))),
            "apns: signing key must be an EC P-256 key".into(),
        ),
        (
            "ed25519 key",
            Box::new(move |c| c.key_pem = Zeroizing::new(pem("PRIVATE KEY", ed.as_ref()))),
            "apns: signing key must be an EC P-256 key".into(),
        ),
        (
            "rsa key",
            Box::new(|c| c.key_pem = Zeroizing::new(RSA_2048_PKCS8.as_bytes().to_vec())),
            "apns: signing key must be an EC P-256 key".into(),
        ),
        (
            "corrupt pkcs8",
            Box::new(|c| c.key_pem = Zeroizing::new(pem("PRIVATE KEY", &[1, 2, 3]))),
            "apns: signing key is not valid PKCS#8".into(),
        ),
        (
            "p256 without its public key",
            Box::new(|c| c.key_pem = Zeroizing::new(p256_without_public_key())),
            "apns: signing key must include its public key (as Apple's .p8 files do)".into(),
        ),
        (
            "http production",
            Box::new(|c| c.production_url = "http://api.push.apple.com".into()),
            "apns: production URL must be an https URL without credentials, query or fragment"
                .into(),
        ),
        (
            "sandbox userinfo",
            Box::new(|c| c.sandbox_url = "https://user:pw@example.com".into()),
            "apns: sandbox URL must be an https URL without credentials, query or fragment".into(),
        ),
    ];
    let good_text = String::from_utf8(good.clone()).unwrap();
    let key_body = good_text.lines().nth(1).unwrap();
    for (name, mutate, want) in cases {
        let mut c = base_config(good.clone());
        mutate(&mut c);
        match ApnsProvider::new(c) {
            Ok(_) => panic!("{name}: accepted"),
            Err(e) => {
                assert_eq!(e.to_string(), want, "{name}");
                assert_no_secret(&e.to_string(), &[key_body, "pw@"]);
            }
        }
    }
    // Go's validation order: ids, then the topic, then the key, then the URLs.
    let mut c = base_config(b"junk".to_vec());
    c.topic.clear();
    assert_eq!(
        ApnsProvider::new(c).err().unwrap().to_string(),
        "apns: topic must be 1-255 printable ASCII characters without spaces"
    );
}

#[test]
fn p3d_apns_ids_and_topic_bounds() {
    assert!(valid_id(&"A".repeat(64)) && !valid_id(&"A".repeat(65)) && !valid_id(""));
    assert!(valid_topic(&"t".repeat(255)) && !valid_topic(&"t".repeat(256)));
    assert!(!valid_topic("a\u{7f}") && !valid_topic("é"));
    assert!(valid_token(&"aB".repeat(100)) && !valid_token(&"a".repeat(201)));
}

#[test]
fn p3d_load_apns_key_file_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let (key, _) = p256_key();
    let good = dir.path().join("AuthKey.p8");
    std::fs::write(&good, &key).unwrap();
    assert_eq!(&**load_apns_key_file(&good).unwrap(), key.as_slice());
    let big = dir.path().join("big.p8");
    std::fs::write(&big, vec![0u8; APNS_MAX_KEY_FILE + 1]).unwrap();
    assert_eq!(
        load_apns_key_file(&big).err().unwrap().to_string(),
        format!("{} is larger than 16384 bytes", big.display())
    );
    let missing = dir.path().join("missing.p8");
    assert!(load_apns_key_file(&missing).is_err());
}

#[tokio::test]
async fn p3d_apns_includes_opaque_routing_and_thread_id() {
    let fx = Fixture::ok().await;
    let m = PushMessage {
        kind: PUSH_KIND_NEEDS_YOU.into(),
        event_id: "ev-route-1".into(),
        title: "GOAT".into(),
        body: "Needs your attention".into(),
        badge: Some(2),
        ttl: Duration::from_secs(60),
        thread_id: "thr_123".into(),
        bot_id: "main".into(),
        environment_id: "node_abc".into(),
        ..PushMessage::default()
    };
    assert_eq!(fx.send(PUSH_ENV_PRODUCTION, &m).await, Delivery::Delivered);
    let payload = fx.gw.seen()[0].json();
    assert_eq!(payload["aps"]["thread-id"], "node_abc:thr_123");
    assert_eq!(payload["aps"]["interruption-level"], "time-sensitive");
    assert_eq!(payload["threadId"], "thr_123");
    assert_eq!(payload["botId"], "main");
    assert_eq!(payload["environmentId"], "node_abc");
    // Without an environment the thread id goes as is.
    let mut bare = m.clone();
    bare.environment_id.clear();
    assert_eq!(
        fx.send(PUSH_ENV_PRODUCTION, &bare).await,
        Delivery::Delivered
    );
    assert_eq!(fx.gw.seen()[1].json()["aps"]["thread-id"], "thr_123");
}

#[tokio::test]
async fn p3d_apns_dismiss_is_a_badge_only_low_priority_push_that_expires_at_once() {
    let fx = Fixture::ok().await;
    let m = PushMessage {
        kind: PUSH_KIND_DISMISS.into(),
        event_id: "evt-dismiss".into(),
        badge: Some(0),
        ttl: Duration::from_secs(3600),
        thread_id: "thread-1".into(),
        environment_id: "node-1".into(),
        ..PushMessage::default()
    };
    assert_eq!(fx.send(PUSH_ENV_PRODUCTION, &m).await, Delivery::Delivered);
    let r = &fx.gw.seen()[0];
    for (k, v) in [
        ("apns-push-type", "alert"),
        ("apns-priority", "5"),
        ("apns-expiration", "0"),
        ("apns-collapse-id", "goat-badge"),
    ] {
        assert_eq!(r.header(k), v, "header {k}");
    }
    assert_eq!(
        r.json(),
        json!({
            "aps": {"badge": 0},
            "v": 1,
            "kind": PUSH_KIND_DISMISS,
            "eventId": "evt-dismiss",
            "threadId": "thread-1",
            "environmentId": "node-1",
        })
    );
}

#[tokio::test]
async fn p3d_apns_alert_interruption_levels() {
    let fx = Fixture::ok().await;
    for kind in [
        PUSH_KIND_NEEDS_YOU,
        PUSH_KIND_BOT_REPLY,
        PUSH_KIND_TURN_FAILED,
    ] {
        let mut m = message();
        m.kind = kind.into();
        assert_eq!(
            fx.send(PUSH_ENV_PRODUCTION, &m).await,
            Delivery::Delivered,
            "{kind}"
        );
    }
    let want = ["time-sensitive", "active", "active"];
    for (i, r) in fx.gw.seen().iter().enumerate() {
        assert_eq!(
            r.json()["aps"]["interruption-level"],
            want[i],
            "request {i}"
        );
        assert_eq!(r.header("apns-priority"), "10");
        assert_ne!(r.header("apns-expiration"), "0");
    }
}

#[tokio::test]
async fn p3d_apns_provider_is_a_shareable_push_provider() {
    let fx = Fixture::ok().await;
    let shared: Arc<dyn PushProvider> = Arc::new(fx.provider);
    let t = target(PUSH_ENV_PRODUCTION, TOKEN);
    let m = message();
    assert_eq!(shared.send(&t, &m).await, Ok(PushOutcome::Delivered));
    let bad = target(PUSH_ENV_PRODUCTION, "nothex");
    assert_eq!(shared.send(&bad, &m).await, Ok(PushOutcome::TokenGone));
}

#[test]
fn p3d_apns_config_debug_never_shows_the_key() {
    let (key, _) = p256_key();
    let shown = format!("{:?}", base_config(key.clone()));
    let text = String::from_utf8(key).unwrap();
    assert_no_secret(&shown, &[text.lines().nth(1).unwrap()]);
}

fn sealed(op: &str, badge: Option<i64>) -> PushMessage {
    PushMessage {
        event_id: "evt-1".into(),
        badge,
        ttl: Duration::from_secs(3600),
        collapse_id: "0123456789abcdef0123456789abcdef".into(),
        sealed: Some(crate::extensions::push::sealed::SealedEnvelope {
            device_id: "dev-1".into(),
            v: 1,
            kid: "AAECAwQFBgcICQoLDA0ODw".into(),
            ep: 1,
            seq: 42,
            op: op.into(),
            collapse_token: "0123456789abcdef0123456789abcdef".into(),
            ct: "A".repeat(2752),
        }),
        ..PushMessage::default()
    }
}

#[tokio::test]
async fn sealed_push_apns_alert_is_neutral_and_mutable() {
    let fx = Fixture::ok().await;
    let m = sealed("alert", None);
    assert_eq!(fx.send(PUSH_ENV_PRODUCTION, &m).await, Delivery::Delivered);
    let r = &fx.gw.seen()[0];
    for (k, v) in [
        ("apns-push-type", "alert"),
        ("apns-priority", "10"),
        ("apns-collapse-id", "0123456789abcdef0123456789abcdef"),
    ] {
        assert_eq!(r.header(k), v, "header {k}");
    }
    assert_eq!(
        r.json(),
        json!({
            "aps": {"alert": {"title": "GOAT", "body": "New notification"}, "mutable-content": 1, "sound": "default"},
            "goat_seal": {"v": 1, "kid": "AAECAwQFBgcICQoLDA0ODw", "ep": 1, "seq": 42, "op": "alert",
                "c": "0123456789abcdef0123456789abcdef", "ct": "A".repeat(2752)},
        })
    );
}

#[tokio::test]
async fn sealed_push_apns_clear_shows_nothing_sets_the_badge_and_wakes_the_app() {
    let fx = Fixture::ok().await;
    let m = sealed("clear", Some(2));
    assert_eq!(fx.send(PUSH_ENV_PRODUCTION, &m).await, Delivery::Delivered);
    let r = &fx.gw.seen()[0];
    assert_eq!(r.header("apns-push-type"), "alert");
    assert_eq!(r.header("apns-priority"), "5");
    assert_eq!(r.json()["aps"], json!({"badge": 2, "content-available": 1}));
    assert_eq!(r.json()["goat_seal"]["op"], "clear");
}
