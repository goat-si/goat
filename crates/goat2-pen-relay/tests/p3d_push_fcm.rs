//! The FCM provider through its public API only, as `serve` (P3-D) and the relay's push service use it: a service
//! account file loaded with `load_fcm_credentials_file`, `FcmProvider::new`, and `PushProvider::send` on a shared
//! trait object, against an in-process gateway on loopback that serves both the OAuth token endpoint and the send
//! API and that the client trusts through `PushHttpClient::with_roots`.

#[path = "../src/extensions/push/jwt/test_gateway.rs"]
mod gateway;
#[path = "../src/extensions/push/jwt/test_keys.rs"]
mod keys;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gateway::{Alpn, Gateway, Reply, TestClock, assert_no_secret, responder};
use goat2_pen_relay::Clock;
use goat2_pen_relay::extensions::push::fcm::{FcmConfig, FcmProvider, load_fcm_credentials_file};
use goat2_pen_relay::extensions::push::jwt::PushHttpClient;
use goat2_pen_relay::extensions::push::provider::{
    PUSH_ENV_PRODUCTION, PUSH_KIND_BOT_REPLY, PUSH_PLATFORM_ANDROID,
};
use goat2_pen_relay::extensions::push::{
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
};

const TOKEN: &str = "dQw4w9WgXcQ:APA91bHun4MxP5egoKMwt2KZFBaFUH-1RYqx_test-registration-token";

impl Clock for TestClock {
    fn now(&self) -> SystemTime {
        self.get()
    }
}

fn write_credentials(dir: &std::path::Path) -> std::path::PathBuf {
    let creds = serde_json::json!({
        "type": "service_account",
        "project_id": "my-proj",
        "private_key_id": "0123456789abcdef0123456789abcdef01234567",
        "private_key": keys::RSA_2048_PKCS8,
        "client_email": "relay@my-proj.iam.gserviceaccount.com",
        "token_uri": "https://evil.invalid/token",
    });
    let path = dir.join("service-account.json");
    std::fs::write(&path, serde_json::to_vec(&creds).unwrap()).unwrap();
    path
}

fn reply() -> PushMessage {
    PushMessage {
        kind: PUSH_KIND_BOT_REPLY.into(),
        event_id: "evt-1".into(),
        title: "GOAT".into(),
        body: "New bot reply".into(),
        ttl: Duration::from_secs(600),
        collapse_id: "goat-bot-reply".into(),
        ..PushMessage::default()
    }
}

fn device(token: &str) -> PushTarget {
    PushTarget {
        platform: PUSH_PLATFORM_ANDROID.into(),
        environment: PUSH_ENV_PRODUCTION.into(),
        token: token.into(),
    }
}

#[tokio::test]
async fn p3d_fcm_public_api_mints_a_token_delivers_and_maps_outcomes() {
    let unregistered =
        r#"{"error":{"code":404,"status":"NOT_FOUND","details":[{"errorCode":"UNREGISTERED"}]}}"#;
    let gw = Gateway::start(
        Alpn::Both,
        responder(move |s, n| {
            if s.path == "/token" {
                return Reply::body(
                    200,
                    format!(r#"{{"access_token":"ya29.it-{n}","expires_in":3600,"token_type":"Bearer"}}"#),
                );
            }
            match n {
                0 => Reply::body(200, "{}"),
                1 => Reply::body(404, unregistered),
                _ => Reply::body(503, r#"{"error":{"code":503,"status":"UNAVAILABLE"}}"#),
            }
        }),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let provider: Arc<dyn PushProvider> = Arc::new(
        FcmProvider::new(FcmConfig {
            credentials_json: load_fcm_credentials_file(write_credentials(dir.path())).unwrap(),
            token_url: format!("{}/token", gw.url),
            send_url: gw.url.clone(),
            http_client: Some(PushHttpClient::with_roots(gw.roots.clone())),
            clock: Some(TestClock::new()),
            ..FcmConfig::default()
        })
        .unwrap(),
    );
    let m = reply();
    assert_eq!(
        provider.send(&device(TOKEN), &m).await,
        Ok(PushOutcome::Delivered)
    );
    assert_eq!(
        provider.send(&device(TOKEN), &m).await,
        Ok(PushOutcome::TokenGone)
    );
    let failed = provider.send(&device(TOKEN), &m).await;
    assert_eq!(
        failed,
        Err(PushProviderError("fcm: status 503 UNAVAILABLE".into()))
    );
    assert_eq!(gw.count("/token"), 1, "one access token for every send");
    let sends: Vec<_> = gw
        .seen()
        .into_iter()
        .filter(|s| s.path != "/token")
        .collect();
    assert_eq!(sends.len(), 3);
    assert_eq!(sends[0].path, "/v1/projects/my-proj/messages:send");
    assert_eq!(sends[0].header("authorization"), "Bearer ya29.it-0");
    assert_eq!(
        sends[0].json()["message"]["android"]["notification"]["channel_id"],
        "bot_replies"
    );
    if let Err(e) = failed {
        assert_no_secret(&e.0, &[TOKEN, "ya29", "New bot reply"]);
    }
}

#[test]
fn p3d_fcm_public_api_setup_errors_use_go_texts() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty.json");
    std::fs::write(&empty, b"").unwrap();
    assert_eq!(
        load_fcm_credentials_file(&empty).unwrap_err().to_string(),
        format!("{} is empty", empty.display())
    );
    let err = FcmProvider::new(FcmConfig {
        credentials_json: load_fcm_credentials_file(write_credentials(dir.path())).unwrap(),
        project_id: "Not_Valid".into(),
        ..FcmConfig::default()
    })
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "fcm: project id must be 1-63 characters of a-z, 0-9 and '-'"
    );
    // Google's endpoints by default; the credentials' token_uri is never used.
    let p = FcmProvider::new(FcmConfig {
        credentials_json: load_fcm_credentials_file(write_credentials(dir.path())).unwrap(),
        ..FcmConfig::default()
    })
    .unwrap();
    assert_eq!(p.token_url(), "https://oauth2.googleapis.com/token");
    assert_eq!(
        p.send_url(),
        "https://fcm.googleapis.com/v1/projects/my-proj/messages:send"
    );
}
