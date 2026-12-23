//! Ports `push_fcm_test.go` and the FCM case of `push_dismiss_test.go`, against one in-process HTTP/2 gateway on
//! loopback that serves both the OAuth token endpoint (`/token`) and the send API.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use ring::signature::{self, RsaKeyPair};
use serde_json::json;
use zeroize::Zeroizing;

use super::*;
use crate::extensions::push::apns::tests::pem;
use crate::extensions::push::jwt::test_gateway::{
    Alpn, Gateway, Reply, Seen, TestClock, assert_no_secret, decode_segment, responder,
};
use crate::extensions::push::jwt::test_keys::{RSA_1024_PKCS8, RSA_2048_PKCS1, RSA_2048_PKCS8};
use crate::extensions::push::provider::{
    PUSH_ENV_PRODUCTION, PUSH_KIND_BOT_REPLY, PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU,
    PUSH_KIND_TURN_COMPLETED, PUSH_KIND_TURN_FAILED, PUSH_PLATFORM_ANDROID,
};

const PROJECT: &str = "my-proj";
const EMAIL: &str = "relay@my-proj.iam.gserviceaccount.com";
const KEY_ID: &str = "0123456789abcdef0123456789abcdef01234567";
const TOKEN: &str = "dQw4w9WgXcQ:APA91bHun4MxP5egoKMwt2KZFBaFUH-1RYqx_test-registration-token";
const SEND_PATH: &str = "/v1/projects/my-proj/messages:send";

/// A service account JSON for `key_pem` (`fcmTestCredentials`); `mutate` edits the fields first.
fn credentials(
    key_pem: &str,
    token_uri: &str,
    mutate: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>),
) -> Zeroizing<Vec<u8>> {
    let mut creds = json!({
        "type": "service_account",
        "project_id": PROJECT,
        "private_key_id": KEY_ID,
        "private_key": key_pem,
        "client_email": EMAIL,
        "client_id": "100000000000000000000",
        "auth_uri": "https://accounts.google.com/o/oauth2/auth",
        "token_uri": token_uri,
        "auth_provider_x509_cert_url": "https://www.googleapis.com/oauth2/v1/certs",
        "universe_domain": "googleapis.com",
    });
    mutate(creds.as_object_mut().unwrap());
    Zeroizing::new(serde_json::to_vec(&creds).unwrap())
}

fn good_credentials() -> Zeroizing<Vec<u8>> {
    credentials(
        RSA_2048_PKCS8,
        "https://oauth2.googleapis.com/token",
        |_| {},
    )
}

fn rsa_public_key() -> Vec<u8> {
    let mut r: &[u8] = RSA_2048_PKCS8.as_bytes();
    let der = rustls_pki_types::pem::from_buf(&mut r).unwrap().unwrap().1;
    let pair = RsaKeyPair::from_pkcs8(&der).unwrap();
    use ring::signature::KeyPair as _;
    pair.public_key().as_ref().to_vec()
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

fn target(token: &str) -> PushTarget {
    PushTarget {
        platform: PUSH_PLATFORM_ANDROID.into(),
        environment: PUSH_ENV_PRODUCTION.into(),
        token: token.into(),
    }
}

type CredsEdit = Box<dyn FnOnce(&mut serde_json::Map<String, serde_json::Value>)>;
type Answer = Arc<dyn Fn(usize) -> Reply + Send + Sync>;

#[derive(Default)]
struct Shared {
    problems: Vec<String>,
    token_answer: Option<Answer>,
}

struct Fixture {
    clock: Arc<TestClock>,
    gw: Gateway,
    client: PushHttpClient,
    provider: FcmProvider,
    shared: Arc<Mutex<Shared>>,
}

/// Checks the JWT bearer grant the provider posts to the token endpoint (`checkAssertion`).
fn check_assertion(s: &Seen, clock: &TestClock, aud: &str, public_key: &[u8]) -> Vec<String> {
    let mut problems = Vec::new();
    if s.method != "POST" || s.header("content-type") != "application/x-www-form-urlencoded" {
        problems.push(format!(
            "token request {} with content-type {:?}",
            s.method,
            s.header("content-type")
        ));
    }
    let form: Vec<(String, String)> = url::form_urlencoded::parse(&s.body).into_owned().collect();
    let get = |k: &str| {
        form.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    if get("grant_type") != "urn:ietf:params:oauth:grant-type:jwt-bearer" {
        problems.push(format!("grant_type = {:?}", get("grant_type")));
    }
    let assertion = get("assertion");
    let parts: Vec<&str> = assertion.split('.').collect();
    if parts.len() != 3 {
        problems.push(format!("assertion has {} parts", parts.len()));
        return problems;
    }
    let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(parts[2])
        .unwrap_or_default();
    let signed = format!("{}.{}", parts[0], parts[1]);
    if signature::UnparsedPublicKey::new(&signature::RSA_PKCS1_2048_8192_SHA256, public_key)
        .verify(signed.as_bytes(), &sig)
        .is_err()
    {
        problems.push("assertion signature does not verify".into());
    }
    let header = decode_segment(parts[0]);
    if header != json!({"alg": "RS256", "typ": "JWT", "kid": KEY_ID}) {
        problems.push(format!("assertion header = {header}"));
    }
    let now = clock.unix();
    let want = json!({
        "iss": EMAIL,
        "scope": "https://www.googleapis.com/auth/firebase.messaging",
        "aud": aud,
        "iat": now,
        "exp": now + 3600,
    });
    let claims = decode_segment(parts[1]);
    if claims != want {
        problems.push(format!("assertion claims = {claims}, want {want}"));
    }
    problems
}

impl Fixture {
    async fn new(send: impl Fn(usize) -> Reply + Send + Sync + 'static) -> Fixture {
        Fixture::with_alpn(Alpn::H2, send).await
    }

    async fn with_alpn(
        alpn: Alpn,
        send: impl Fn(usize) -> Reply + Send + Sync + 'static,
    ) -> Fixture {
        let clock = TestClock::new();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let public_key = rsa_public_key();
        let gw_url = Arc::new(Mutex::new(String::new()));
        let gw = {
            let clock = clock.clone();
            let shared = shared.clone();
            let gw_url = gw_url.clone();
            Gateway::start(
                alpn,
                responder(move |s, n| {
                    if s.path == "/token" {
                        let aud = format!("{}/token", gw_url.lock().unwrap());
                        let problems = check_assertion(s, &clock, &aud, &public_key);
                        let mut sh = shared.lock().unwrap();
                        sh.problems.extend(problems);
                        return match &sh.token_answer {
                            Some(answer) => answer(n),
                            None => Reply::body(
                                200,
                                format!(
                                    r#"{{"access_token":"ya29.test-{}","expires_in":3600,"token_type":"Bearer"}}"#,
                                    n + 1
                                ),
                            ),
                        }
                        .header("content-type", "application/json");
                    }
                    send(n)
                }),
            )
            .await
        };
        *gw_url.lock().unwrap() = gw.url.clone();
        let client = PushHttpClient::with_roots(gw.roots.clone());
        let provider = FcmProvider::new(FcmConfig {
            credentials_json: good_credentials(),
            token_url: format!("{}/token", gw.url),
            send_url: gw.url.clone(),
            http_client: Some(client.clone()),
            clock: Some(clock.clone()),
            ..FcmConfig::default()
        })
        .expect("FcmProvider::new");
        Fixture {
            clock,
            gw,
            client,
            provider,
            shared,
        }
    }

    async fn ok() -> Fixture {
        Fixture::new(|_| Reply::body(200, r#"{"name":"projects/my-proj/messages/0:1"}"#)).await
    }

    fn answer_tokens(&self, answer: impl Fn(usize) -> Reply + Send + Sync + 'static) {
        self.shared.lock().unwrap().token_answer = Some(Arc::new(answer));
    }

    async fn send(&self, m: &PushMessage) -> Delivery {
        self.provider.deliver(&target(TOKEN), m).await
    }

    fn oauth_calls(&self) -> usize {
        self.gw.count("/token")
    }

    fn sends(&self) -> Vec<Seen> {
        self.gw
            .seen()
            .into_iter()
            .filter(|s| s.path != "/token")
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let problems = std::mem::take(&mut self.shared.lock().unwrap().problems);
        if !std::thread::panicking() {
            assert!(problems.is_empty(), "token endpoint: {problems:?}");
        }
    }
}

#[tokio::test]
async fn p3d_fcm_send_delivers_with_oauth_access_token() {
    let fx = Fixture::ok().await;
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!(fx.oauth_calls(), 1);
    let sends = fx.sends();
    assert_eq!(sends.len(), 1);
    let s = &sends[0];
    assert_eq!(
        (s.path.as_str(), s.version),
        (SEND_PATH, hyper::Version::HTTP_2)
    );
    assert_eq!(s.header("authorization"), "Bearer ya29.test-1");
    assert_eq!(s.header("content-type"), "application/json; charset=utf-8");
    assert_eq!(
        s.json(),
        json!({"message": {
            "token": TOKEN,
            "notification": {"title": "GOAT", "body": "A bot replied"},
            "data": {"v": "1", "kind": PUSH_KIND_BOT_REPLY, "eventId": "evt-123"},
            "android": {
                "priority": "HIGH",
                "ttl": "3600s",
                "collapse_key": "thread-1",
                "notification": {"channel_id": "bot_replies", "notification_count": 3, "tag": "thread-1"},
            },
        }})
    );
    // Go's field order, sorted data keys and escapes, byte for byte.
    assert_eq!(
        String::from_utf8(s.body.clone()).unwrap(),
        format!(
            r#"{{"message":{{"token":"{TOKEN}","notification":{{"title":"GOAT","body":"A bot replied"}},"data":{{"eventId":"evt-123","kind":"bot_reply","v":"1"}},"android":{{"priority":"HIGH","ttl":"3600s","collapse_key":"thread-1","notification":{{"channel_id":"bot_replies","tag":"thread-1","notification_count":3}}}}}}}}"#
        )
    );
}

#[tokio::test]
async fn p3d_fcm_needs_you_channel_and_optional_fields() {
    let fx = Fixture::ok().await;
    let mut m = message();
    m.kind = PUSH_KIND_NEEDS_YOU.into();
    m.badge = None;
    m.collapse_id.clear();
    m.ttl = Duration::from_millis(1500);
    assert_eq!(fx.send(&m).await, Delivery::Delivered);
    m.ttl = Duration::from_secs(60 * 24 * 3600);
    assert_eq!(fx.send(&m).await, Delivery::Delivered);
    for (i, ttl) in ["2s", "2419200s"].iter().enumerate() {
        let body = fx.sends()[i].json();
        let android = &body["message"]["android"];
        assert_eq!(android["ttl"], *ttl, "send {i}");
        // Every needs_you has its own collapse key and tray tag, so FCM's default collapsing of notification
        // messages never folds one approval into another.
        assert_eq!(android["collapse_key"], m.event_id.as_str());
        assert_eq!(
            android["notification"],
            json!({"channel_id": "needs_you", "tag": m.event_id})
        );
        assert_eq!(body["message"]["data"]["kind"], PUSH_KIND_NEEDS_YOU);
    }
}

#[tokio::test]
async fn p3d_fcm_channels_by_kind() {
    let fx = Fixture::ok().await;
    let kinds = [
        PUSH_KIND_BOT_REPLY,
        PUSH_KIND_TURN_COMPLETED,
        PUSH_KIND_TURN_FAILED,
        PUSH_KIND_NEEDS_YOU,
    ];
    for kind in kinds {
        let mut m = message();
        m.kind = kind.into();
        assert_eq!(fx.send(&m).await, Delivery::Delivered);
    }
    let got: Vec<String> = fx
        .sends()
        .iter()
        .map(|s| {
            s.json()["message"]["android"]["notification"]["channel_id"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(
        got,
        ["bot_replies", "turn_updates", "turn_updates", "needs_you"]
    );
}

#[tokio::test]
async fn p3d_fcm_access_token_cached_and_refreshed() {
    let fx = Fixture::ok().await;
    for _ in 0..5 {
        assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    }
    fx.clock.advance(Duration::from_secs(54 * 60));
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!((fx.oauth_calls(), fx.sends().len()), (1, 6));
    fx.clock.advance(Duration::from_secs(2 * 60)); // past expires_in - 5m
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!(fx.oauth_calls(), 2);
    assert_eq!(
        fx.sends().last().unwrap().header("authorization"),
        "Bearer ya29.test-2"
    );
}

#[tokio::test]
async fn p3d_fcm_token_lifetime_is_capped_and_short_tokens_kept_half_their_life() {
    let fx = Fixture::ok().await;
    fx.answer_tokens(|n| {
        let life = if n == 0 { 300 } else { 10 * 24 * 3600 };
        Reply::body(
            200,
            format!(r#"{{"access_token":"ya29.t{n}","expires_in":{life},"token_type":"bearer"}}"#),
        )
    });
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    fx.clock.advance(Duration::from_secs(149));
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!(fx.oauth_calls(), 1, "a 300 s token is kept for 150 s");
    fx.clock.advance(Duration::from_secs(1));
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!(fx.oauth_calls(), 2);
    // A 10-day token is capped at 24 h and refreshed 5 minutes early.
    fx.clock
        .advance(Duration::from_secs(24 * 3600 - 5 * 60 - 1));
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!(fx.oauth_calls(), 2);
    fx.clock.advance(Duration::from_secs(1));
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    assert_eq!(fx.oauth_calls(), 3);
}

#[tokio::test]
async fn p3d_fcm_concurrent_sends_share_one_token_fetch() {
    let fx = Arc::new(Fixture::ok().await);
    let mut joins = Vec::new();
    for _ in 0..16 {
        let fx = fx.clone();
        joins.push(tokio::spawn(async move { fx.send(&message()).await }));
    }
    for j in joins {
        assert_eq!(j.await.unwrap(), Delivery::Delivered);
    }
    assert_eq!((fx.oauth_calls(), fx.sends().len()), (1, 16));
}

#[tokio::test]
async fn p3d_fcm_unauthorized_refreshes_and_retries_once() {
    let fx = Fixture::new(|n| {
        if n == 0 {
            Reply::body(401, r#"{"error":{"code":401,"status":"UNAUTHENTICATED"}}"#)
        } else {
            Reply::body(200, "{}")
        }
    })
    .await;
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    let sends = fx.sends();
    assert_eq!((fx.oauth_calls(), sends.len()), (2, 2));
    assert_eq!(sends[0].header("authorization"), "Bearer ya29.test-1");
    assert_eq!(sends[1].header("authorization"), "Bearer ya29.test-2");

    let always =
        Fixture::new(|_| Reply::body(401, r#"{"error":{"code":401,"status":"UNAUTHENTICATED"}}"#))
            .await;
    assert_eq!(
        always.send(&message()).await,
        Delivery::failed("fcm: status 401 UNAUTHENTICATED")
    );
    assert_eq!(
        (always.oauth_calls(), always.sends().len()),
        (2, 2),
        "exactly one retry"
    );
}

#[tokio::test]
async fn p3d_fcm_gateway_outcomes() {
    let unregistered = r#"{"error":{"code":400,"message":"Requested entity was not found.","status":"INVALID_ARGUMENT","details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"UNREGISTERED"}]}}"#;
    let cases: Vec<(&str, u16, &str, PushOutcome, &str)> = vec![
        // A 404 without UNREGISTERED (wrong project, wrong endpoint) is not a dead token.
        (
            "404",
            404,
            r#"{"error":{"code":404,"status":"NOT_FOUND"}}"#,
            PushOutcome::Failed,
            "NOT_FOUND",
        ),
        ("404 no body", 404, "", PushOutcome::Failed, "unknown"),
        (
            "400 UNREGISTERED",
            400,
            unregistered,
            PushOutcome::TokenGone,
            "UNREGISTERED",
        ),
        (
            "400 INVALID_ARGUMENT",
            400,
            r#"{"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"errorCode":"INVALID_ARGUMENT"}]}}"#,
            PushOutcome::Failed,
            "INVALID_ARGUMENT",
        ),
        (
            "403 SENDER_ID_MISMATCH",
            403,
            r#"{"error":{"code":403,"status":"PERMISSION_DENIED","details":[{"errorCode":"SENDER_ID_MISMATCH"}]}}"#,
            PushOutcome::Failed,
            "SENDER_ID_MISMATCH",
        ),
        (
            "429",
            429,
            r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"errorCode":"QUOTA_EXCEEDED"}]}}"#,
            PushOutcome::Failed,
            "QUOTA_EXCEEDED",
        ),
        (
            "500",
            500,
            r#"{"error":{"code":500,"status":"INTERNAL"}}"#,
            PushOutcome::Failed,
            "INTERNAL",
        ),
        (
            "details with no code fall back to the status",
            503,
            r#"{"error":{"status":"UNAVAILABLE","details":[{"@type":"x"}]}}"#,
            PushOutcome::Failed,
            "UNAVAILABLE",
        ),
        (
            "a mistyped field makes the whole answer unknown",
            500,
            r#"{"error":{"status":"INTERNAL","details":[{"errorCode":7}]}}"#,
            PushOutcome::Failed,
            "unknown",
        ),
    ];
    for (name, status, body, want, code) in cases {
        let body = body.to_string();
        let fx = Fixture::new(move |_| Reply::body(status, body.clone())).await;
        let got = fx.send(&message()).await;
        assert_eq!(got.outcome(), want, "{name}");
        let text = &got.error().unwrap().0;
        assert_eq!(text, &format!("fcm: status {status} {code}"), "{name}");
        assert!(
            !text.contains("Requested entity"),
            "{name}: carries gateway free text"
        );
    }
}

#[tokio::test]
async fn p3d_fcm_never_contacts_the_credentials_token_uri() {
    let evil = Gateway::counting().await;
    let fx = Fixture::ok().await;
    let p = FcmProvider::new(FcmConfig {
        credentials_json: credentials(RSA_2048_PKCS8, &format!("{}/token", evil.url), |_| {}),
        token_url: format!("{}/token", fx.gw.url),
        send_url: fx.gw.url.clone(),
        http_client: Some(fx.client.clone()),
        clock: Some(fx.clock.clone()),
        ..FcmConfig::default()
    })
    .unwrap();
    assert_eq!(
        p.deliver(&target(TOKEN), &message()).await,
        Delivery::Delivered
    );
    assert_eq!(evil.seen().len(), 0, "credentials token_uri was contacted");
    assert_eq!(fx.oauth_calls(), 1);
    // Without a token URL the default Google endpoint is used, never token_uri.
    let d = FcmProvider::new(FcmConfig {
        credentials_json: credentials(RSA_2048_PKCS8, &format!("{}/token", evil.url), |_| {}),
        ..FcmConfig::default()
    })
    .unwrap();
    assert_eq!(d.token_url(), "https://oauth2.googleapis.com/token");
    assert_eq!(
        d.send_url(),
        format!("https://fcm.googleapis.com{SEND_PATH}")
    );
}

#[tokio::test]
async fn p3d_fcm_redirect_is_not_followed() {
    let target_gw = Gateway::counting().await;
    let location = format!("{}{SEND_PATH}", target_gw.url);
    let fx = Fixture::new(move |_| Reply::status(307).header("location", &location)).await;
    assert_eq!(
        fx.send(&message()).await,
        Delivery::failed("fcm: status 307 unknown")
    );

    let tok = Fixture::ok().await;
    let location = format!("{}/token", target_gw.url);
    tok.answer_tokens(move |_| Reply::status(302).header("location", &location));
    assert_eq!(
        tok.send(&message()).await,
        Delivery::failed("fcm: oauth: status 302 unknown")
    );
    assert_eq!(tok.sends().len(), 0, "sent without an access token");
    assert_eq!(target_gw.seen().len(), 0, "redirect target got a request");
}

#[tokio::test]
async fn p3d_fcm_rejects_bad_token_responses() {
    let oversize = format!(
        r#"{{"access_token":"{}","expires_in":3600,"token_type":"Bearer"}}"#,
        "a".repeat(5000)
    );
    let cases: Vec<(&str, u16, String, &str)> = vec![
        (
            "not bearer",
            200,
            r#"{"access_token":"ya29.x","expires_in":3600,"token_type":"MAC"}"#.into(),
            "fcm: oauth: token type is not bearer",
        ),
        (
            "empty token",
            200,
            r#"{"access_token":"","expires_in":3600,"token_type":"Bearer"}"#.into(),
            "fcm: oauth: access token is missing or malformed",
        ),
        (
            "token with space",
            200,
            r#"{"access_token":"ya29 x","expires_in":3600,"token_type":"Bearer"}"#.into(),
            "fcm: oauth: access token is missing or malformed",
        ),
        (
            "zero expiry",
            200,
            r#"{"access_token":"ya29.x","expires_in":0,"token_type":"Bearer"}"#.into(),
            "fcm: oauth: expires_in is not positive",
        ),
        (
            "fractional expiry",
            200,
            r#"{"access_token":"ya29.x","expires_in":3600.5,"token_type":"Bearer"}"#.into(),
            "fcm: oauth: token response is not valid JSON",
        ),
        (
            "string expiry",
            200,
            r#"{"access_token":"ya29.x","expires_in":"3600","token_type":"Bearer"}"#.into(),
            "fcm: oauth: token response is not valid JSON",
        ),
        (
            "not json",
            200,
            "ya29.x".into(),
            "fcm: oauth: token response is not valid JSON",
        ),
        (
            "invalid_grant",
            400,
            r#"{"error":"invalid_grant","error_description":"Invalid JWT Signature."}"#.into(),
            "fcm: oauth: status 400 invalid_grant",
        ),
        (
            "oversize token",
            200,
            oversize,
            "fcm: oauth: access token is missing or malformed",
        ),
    ];
    for (name, status, body, text) in cases {
        let fx = Fixture::ok().await;
        fx.answer_tokens(move |_| Reply::body(status, body.clone()));
        let got = fx.send(&message()).await;
        assert_eq!(got, Delivery::failed(text), "{name}");
        assert_eq!(
            fx.sends().len(),
            0,
            "{name}: sent with a rejected access token"
        );
        assert_no_secret(text, &["ya29", "Invalid JWT"]);
    }
}

#[tokio::test]
async fn p3d_fcm_malformed_registration_token_is_gone_without_network() {
    let fx = Fixture::ok().await;
    let long = "a".repeat(4097);
    for tok in ["", "has space", "tab\there", long.as_str(), "caf\u{e9}"] {
        assert_eq!(
            fx.provider.deliver(&target(tok), &message()).await,
            Delivery::gone("fcm: registration token is empty, too long or malformed"),
            "{} bytes",
            tok.len()
        );
    }
    let mut m = message();
    m.kind = "other".into();
    assert_eq!(
        fx.send(&m).await,
        Delivery::failed("fcm: unknown push kind")
    );
    assert_eq!((fx.oauth_calls(), fx.sends().len()), (0, 0));
}

#[tokio::test]
async fn p3d_fcm_dropping_a_send_during_the_token_fetch_frees_the_fetch() {
    // Go's TestFCMHonorsCanceledContext: a caller cancels by dropping the send, here while it holds the one
    // token fetch; the next send must fetch on its own.
    let fx = Fixture::ok().await;
    fx.answer_tokens(|n| {
        let reply = Reply::body(
            200,
            format!(r#"{{"access_token":"ya29.t{n}","expires_in":3600,"token_type":"Bearer"}}"#),
        );
        if n == 0 {
            reply.delayed(Duration::from_secs(10))
        } else {
            reply
        }
    });
    let t = target(TOKEN);
    let m = message();
    // Drop the send only once the token endpoint holds its request, so a loaded machine cannot drop it earlier.
    let mut pending = fx.provider.send(&t, &m);
    let waited = tokio::time::timeout(Duration::from_secs(10), async {
        while fx.oauth_calls() == 0 {
            tokio::select! {
                done = &mut pending => panic!("the send finished early: {done:?}"),
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    })
    .await;
    assert!(waited.is_ok(), "the token endpoint never saw the request");
    drop(pending);
    let next = tokio::time::timeout(Duration::from_secs(5), fx.provider.send(&t, &m)).await;
    assert_eq!(
        next.expect("the dropped fetch still blocks"),
        Ok(PushOutcome::Delivered)
    );
    assert_eq!(fx.sends()[0].header("authorization"), "Bearer ya29.t1");
}

#[tokio::test]
async fn p3d_fcm_errors_never_contain_tokens_or_payload() {
    let leaky = format!(
        r#"{{"error":{{"code":400,"message":"bad token {TOKEN}","status":"INVALID_ARGUMENT","details":[{{"errorCode":"{TOKEN}"}}]}}}}"#
    );
    let fx = Fixture::new(move |_| Reply::body(400, leaky.clone())).await;
    let got = fx.send(&message()).await;
    assert_eq!(got, Delivery::failed("fcm: status 400 unknown"));
    assert_no_secret(
        &got.error().unwrap().0,
        &[TOKEN, "ya29", "A bot replied", "evt-123"],
    );

    // A transport failure on the send after a token was minted.
    let down = Fixture::ok().await;
    assert_eq!(down.send(&message()).await, Delivery::Delivered);
    down.gw.close();
    let got = down.send(&message()).await;
    assert_eq!(got.outcome(), PushOutcome::Failed);
    let text = &got.error().unwrap().0;
    assert!(text.starts_with("fcm: request failed: "), "{text}");
    assert_no_secret(text, &[TOKEN, "ya29", "A bot replied"]);
}

#[tokio::test]
async fn p3d_fcm_token_endpoint_over_http1_and_sends_over_http2() {
    // The OAuth endpoint and the send API may speak HTTP/1.1 (Go's transport falls back by ALPN).
    let fx = Fixture::with_alpn(Alpn::Http1, |_| Reply::body(200, "{}")).await;
    assert_eq!(fx.send(&message()).await, Delivery::Delivered);
    let seen = fx.gw.seen();
    assert!(seen.iter().all(|s| s.version == hyper::Version::HTTP_11));
    assert_eq!(seen.len(), 2);
}

#[tokio::test]
async fn p3d_fcm_includes_opaque_routing_in_data() {
    let fx = Fixture::ok().await;
    let m = PushMessage {
        kind: PUSH_KIND_BOT_REPLY.into(),
        event_id: "ev-fcm-1".into(),
        title: "GOAT".into(),
        body: "New bot reply".into(),
        badge: Some(5),
        ttl: Duration::from_secs(60),
        collapse_id: "goat-bot-reply".into(),
        thread_id: "thr_456".into(),
        bot_id: "main".into(),
        environment_id: "node_xyz".into(),
        ..PushMessage::default()
    };
    assert_eq!(fx.send(&m).await, Delivery::Delivered);
    let data = fx.sends()[0].json()["message"]["data"].clone();
    assert_eq!(
        data,
        json!({"v": "1", "kind": PUSH_KIND_BOT_REPLY, "eventId": "ev-fcm-1", "threadId": "thr_456", "botId": "main", "environmentId": "node_xyz"})
    );
}

#[tokio::test]
async fn p3d_fcm_dismiss_is_data_only() {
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
    assert_eq!(fx.send(&m).await, Delivery::Delivered);
    assert_eq!(
        fx.sends()[0].json(),
        json!({"message": {
            "token": TOKEN,
            "data": {"v": "1", "kind": PUSH_KIND_DISMISS, "eventId": "evt-dismiss", "threadId": "thread-1", "environmentId": "node-1", "badge": "0"},
            "android": {"priority": "NORMAL", "ttl": "3600s", "collapse_key": "goat-dismiss:thread-1"},
        }})
    );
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
async fn sealed_push_fcm_is_data_only() {
    let fx = Fixture::ok().await;
    for (op, priority) in [("alert", "HIGH"), ("clear", "NORMAL")] {
        // A clear's badge is for iOS; Android reads it from the sealed payload.
        let m = sealed(op, (op == "clear").then_some(2));
        assert_eq!(fx.send(&m).await, Delivery::Delivered);
        let sent = fx.sends().last().unwrap().json();
        assert_eq!(
            sent,
            json!({"message": {
                "token": TOKEN,
                "data": {"goat_seal_v": "1", "goat_seal_kid": "AAECAwQFBgcICQoLDA0ODw", "goat_seal_ep": "1",
                    "goat_seal_seq": "42", "goat_seal_op": op, "goat_seal_c": "0123456789abcdef0123456789abcdef",
                    "goat_seal_ct": "A".repeat(2752)},
                "android": {"priority": priority, "ttl": "3600s", "collapse_key": "0123456789abcdef0123456789abcdef"},
            }})
        );
    }
}

mod setup;
