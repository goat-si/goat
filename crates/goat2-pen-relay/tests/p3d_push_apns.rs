//! The APNs provider through its public API only, as `serve` (P3-D) and the relay's push service use it: a key file
//! loaded with `load_apns_key_file`, `ApnsProvider::new`, and `PushProvider::send` on a shared trait object, against
//! an in-process HTTP/2 gateway on loopback that the client trusts through `PushHttpClient::with_roots`.

#[path = "../src/extensions/push/jwt/test_gateway.rs"]
mod gateway;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use gateway::{Alpn, Gateway, Reply, TestClock, assert_no_secret, responder};
use goat2_pen_relay::Clock;
use goat2_pen_relay::extensions::push::apns::{ApnsConfig, ApnsProvider, load_apns_key_file};
use goat2_pen_relay::extensions::push::jwt::{Delivery, PushHttpClient};
use goat2_pen_relay::extensions::push::provider::{
    PUSH_ENV_PRODUCTION, PUSH_ENV_SANDBOX, PUSH_KIND_NEEDS_YOU, PUSH_PLATFORM_IOS,
};
use goat2_pen_relay::extensions::push::{
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};

const TOKEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

impl Clock for TestClock {
    fn now(&self) -> SystemTime {
        self.get()
    }
}

/// A fresh .p8 file (PKCS#8 P-256 with its public key, as Apple issues them) in `dir`.
fn write_p8(dir: &std::path::Path) -> std::path::PathBuf {
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(doc.as_ref());
    let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END PRIVATE KEY-----\n");
    let path = dir.join("AuthKey_KEY1234567.p8");
    std::fs::write(&path, pem).unwrap();
    path
}

fn needs_you() -> PushMessage {
    PushMessage {
        kind: PUSH_KIND_NEEDS_YOU.into(),
        event_id: "evt-1".into(),
        title: "GOAT".into(),
        body: "Needs your attention".into(),
        badge: Some(1),
        ttl: Duration::from_secs(600),
        thread_id: "thr_1".into(),
        environment_id: "node_1".into(),
        ..PushMessage::default()
    }
}

fn device(env: &str, token: &str) -> PushTarget {
    PushTarget {
        platform: PUSH_PLATFORM_IOS.into(),
        environment: env.into(),
        token: token.into(),
    }
}

#[tokio::test]
async fn p3d_apns_public_api_delivers_and_maps_outcomes() {
    let gw = Gateway::start(
        Alpn::H2,
        responder(|s, _| match s.path.as_str() {
            p if p.starts_with("/sandbox/") => Reply::body(410, r#"{"reason":"Unregistered"}"#),
            p if p.ends_with("/ffff") => Reply::body(429, r#"{"reason":"TooManyRequests"}"#),
            _ => Reply::status(200),
        }),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let key = load_apns_key_file(write_p8(dir.path())).unwrap();
    let clock = TestClock::new();
    let provider: Arc<dyn PushProvider> = Arc::new(
        ApnsProvider::new(ApnsConfig {
            key_pem: key,
            key_id: "KEY1234567".into(),
            team_id: "TEAM123456".into(),
            topic: "si.goat.app".into(),
            production_url: format!("{}/prod", gw.url),
            sandbox_url: format!("{}/sandbox", gw.url),
            http_client: Some(PushHttpClient::with_roots(gw.roots.clone())),
            clock: Some(clock.clone()),
        })
        .unwrap(),
    );
    let m = needs_you();
    assert_eq!(
        provider.send(&device(PUSH_ENV_PRODUCTION, TOKEN), &m).await,
        Ok(PushOutcome::Delivered)
    );
    assert_eq!(
        provider.send(&device(PUSH_ENV_SANDBOX, TOKEN), &m).await,
        Ok(PushOutcome::TokenGone)
    );
    assert_eq!(
        provider
            .send(&device(PUSH_ENV_PRODUCTION, "ffff"), &m)
            .await,
        Err(PushProviderError("apns: status 429 TooManyRequests".into()))
    );
    let seen = gw.seen();
    assert_eq!(seen.len(), 3);
    let first = &seen[0];
    assert_eq!(first.version, hyper::Version::HTTP_2);
    assert_eq!(
        first.header("apns-expiration"),
        (clock.unix() + 600).to_string()
    );
    assert!(first.header("authorization").starts_with("bearer "));
    assert_eq!(first.json()["aps"]["thread-id"], "node_1:thr_1");
}

#[tokio::test]
async fn p3d_apns_public_api_inherent_deliver_keeps_go_error_texts() {
    let gw = Gateway::start(
        Alpn::H2,
        responder(|_, _| Reply::body(400, r#"{"reason":"BadDeviceToken"}"#)),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let provider = ApnsProvider::new(ApnsConfig {
        key_pem: load_apns_key_file(write_p8(dir.path())).unwrap(),
        key_id: "KEY1234567".into(),
        team_id: "TEAM123456".into(),
        topic: "si.goat.app".into(),
        production_url: gw.url.clone(),
        http_client: Some(PushHttpClient::with_roots(gw.roots.clone())),
        ..ApnsConfig::default()
    })
    .unwrap();
    let got = provider
        .deliver(&device(PUSH_ENV_PRODUCTION, TOKEN), &needs_you())
        .await;
    assert_eq!(got.outcome(), PushOutcome::TokenGone);
    assert_eq!(
        got,
        Delivery::TokenGone(PushProviderError("apns: status 400 BadDeviceToken".into()))
    );
    assert_no_secret(&got.error().unwrap().0, &[TOKEN]);
}

#[test]
fn p3d_apns_public_api_setup_errors_use_go_texts() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.p8");
    let missing_err = load_apns_key_file(&missing).unwrap_err().to_string();
    #[cfg(unix)]
    assert_eq!(
        missing_err,
        format!("open {}: no such file or directory", missing.display())
    );
    #[cfg(not(unix))]
    {
        let os_err = std::fs::File::open(&missing).unwrap_err();
        let raw = os_err.to_string();
        let stripped = match (os_err.raw_os_error(), raw.rfind(" (os error ")) {
            (Some(_), Some(i)) => &raw[..i],
            _ => raw.as_str(),
        };
        let mut chars = stripped.chars();
        let lowered: String = match chars.next() {
            Some(first) => first.to_lowercase().chain(chars).collect(),
            None => String::new(),
        };
        assert_eq!(
            missing_err,
            format!("open {}: {lowered}", missing.display())
        );
        assert!(!missing_err.contains("(os error "), "{missing_err}");
    }
    let err = ApnsProvider::new(ApnsConfig {
        key_id: "KEY1234567".into(),
        team_id: "TEAM123456".into(),
        topic: "si.goat.app".into(),
        ..ApnsConfig::default()
    })
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "apns: signing key must be a PEM PRIVATE KEY (.p8)"
    );
    // The default gateways are Apple's, reached through Mozilla's roots.
    let p = ApnsProvider::new(ApnsConfig {
        key_pem: load_apns_key_file(write_p8(dir.path())).unwrap(),
        key_id: "KEY1234567".into(),
        team_id: "TEAM123456".into(),
        topic: "si.goat.app".into(),
        ..ApnsConfig::default()
    })
    .unwrap();
    assert_eq!(p.production_url(), "https://api.push.apple.com");
    assert_eq!(p.sandbox_url(), "https://api.sandbox.push.apple.com");
}
