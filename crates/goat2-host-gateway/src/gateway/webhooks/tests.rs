use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use hmac::Mac;

use super::*;
use crate::gateway::store::GatewayStore;

const OFFICIAL_SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
const OFFICIAL_ID: &str = "msg_p5jXN8AQM9LWM0D4loKWxJek";
const OFFICIAL_TIMESTAMP: &str = "1614265330";
const OFFICIAL_BODY: &[u8] = br#"{"test": 2432232314}"#;
const OFFICIAL_SIGNATURE: &str = "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=";
const OFFICIAL_NOW_MS: u64 = 1_614_265_330_000;

struct FakeClock {
    now_ms: Arc<AtomicU64>,
}

impl FakeClock {
    fn new(now_ms: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicU64::new(now_ms)),
        }
    }

    fn clock_fn(&self) -> ClockFn {
        let now_ms = Arc::clone(&self.now_ms);
        Arc::new(move || now_ms.load(Ordering::SeqCst))
    }

    fn set(&self, now_ms: u64) {
        self.now_ms.store(now_ms, Ordering::SeqCst);
    }
}

fn request(
    webhook_id: &str,
    headers: BTreeMap<String, String>,
    body: &[u8],
) -> InboundWebhookRequest {
    InboundWebhookRequest::new(webhook_id, headers, body.to_vec())
}

fn official_request(header_prefix: &str) -> InboundWebhookRequest {
    let mut headers = BTreeMap::new();
    headers.insert(format!("{header_prefix}id"), OFFICIAL_ID.to_owned());
    headers.insert(
        format!("{header_prefix}timestamp"),
        OFFICIAL_TIMESTAMP.to_owned(),
    );
    headers.insert(
        format!("{header_prefix}signature"),
        OFFICIAL_SIGNATURE.to_owned(),
    );
    request("standard", headers, OFFICIAL_BODY)
}

fn standard_signature(secret: &WebhookSecret, id: &str, timestamp: &str, body: &[u8]) -> String {
    let mut mac = crate::hmac_key::hmac_sha256(secret.as_bytes());
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("v1,{}", BASE64_STANDARD.encode(mac.finalize().into_bytes()))
}

fn standard_request(
    webhook_id: &str,
    secret: &WebhookSecret,
    id: &str,
    timestamp: &str,
    body: &[u8],
) -> InboundWebhookRequest {
    let mut headers = BTreeMap::new();
    headers.insert("webhook-id".to_owned(), id.to_owned());
    headers.insert("webhook-timestamp".to_owned(), timestamp.to_owned());
    headers.insert(
        "webhook-signature".to_owned(),
        standard_signature(secret, id, timestamp, body),
    );
    request(webhook_id, headers, body)
}

fn accepted(
    gateway: &WebhookIngressGateway,
    req: &InboundWebhookRequest,
) -> WebhookIngressDecision {
    let decision = gateway.verify_delivery(req).expect("verify delivery");
    assert_eq!(decision.verdict, WebhookIngressVerdict::Accepted);
    decision
}

fn register_standard(gateway: &WebhookIngressGateway) -> WebhookSecret {
    let secret = decode_standard_webhooks_secret(OFFICIAL_SECRET).expect("decode official secret");
    gateway
        .register_endpoint(WebhookEndpoint::standard_webhooks(
            "standard",
            secret.clone(),
        ))
        .expect("register Standard Webhooks");
    secret
}

#[test]
fn standard_webhooks_official_vector_aliases_signature_list_and_replay() {
    let clock = FakeClock::new(OFFICIAL_NOW_MS);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    register_standard(&gateway);
    let official = official_request("webhook-");
    let decision = accepted(&gateway, &official);
    assert_eq!(decision.delivery_id.as_deref(), Some(OFFICIAL_ID));
    let replay = gateway.verify_delivery(&official).unwrap();
    assert_eq!(replay.verdict, WebhookIngressVerdict::RejectedReplay);
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(replay.verdict),
        409
    );

    let aliases = WebhookIngressGateway::with_clock(clock.clock_fn());
    register_standard(&aliases);
    accepted(&aliases, &official_request("svix-"));

    let list = WebhookIngressGateway::with_clock(clock.clock_fn());
    register_standard(&list);
    let mut listed = official_request("webhook-");
    listed.headers.insert(
        "webhook-signature".to_owned(),
        format!("v1a,ignored v1,not-base64 {OFFICIAL_SIGNATURE}"),
    );
    accepted(&list, &listed);

    let beyond_cap = WebhookIngressGateway::with_clock(clock.clock_fn());
    register_standard(&beyond_cap);
    let mut capped = official_request("webhook-");
    capped.headers.insert(
        "webhook-signature".to_owned(),
        format!("{} {OFFICIAL_SIGNATURE}", "v0,ignored ".repeat(16)),
    );
    assert_eq!(
        beyond_cap.verify_delivery(&capped).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );
}

#[test]
fn standard_webhooks_rejects_tampering_stale_timestamps_and_ambiguous_aliases() {
    let clock = FakeClock::new(OFFICIAL_NOW_MS);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    register_standard(&gateway);

    let mut tampered = official_request("webhook-");
    tampered.body = br#"{"test": 0}"#.to_vec();
    let tampered = gateway.verify_delivery(&tampered).unwrap();
    assert_eq!(
        tampered.verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(tampered.verdict),
        401
    );

    clock.set(OFFICIAL_NOW_MS + 301_000);
    let stale = gateway
        .verify_delivery(&official_request("webhook-"))
        .unwrap();
    assert_eq!(
        stale.verdict,
        WebhookIngressVerdict::RejectedTimestampOutOfWindow
    );
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(stale.verdict),
        400
    );
    clock.set(OFFICIAL_NOW_MS);

    let mut conflicting_id = official_request("webhook-");
    conflicting_id
        .headers
        .insert("svix-id".to_owned(), "msg_other".to_owned());
    assert_eq!(
        gateway.verify_delivery(&conflicting_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    let mut duplicate_id = official_request("webhook-");
    duplicate_id
        .headers
        .insert("Webhook-Id".to_owned(), OFFICIAL_ID.to_owned());
    assert_eq!(
        gateway.verify_delivery(&duplicate_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    let mut conflicting_timestamp = official_request("webhook-");
    conflicting_timestamp
        .headers
        .insert("svix-timestamp".to_owned(), "1614265331".to_owned());
    assert_eq!(
        gateway
            .verify_delivery(&conflicting_timestamp)
            .unwrap()
            .verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    let mut missing_id = official_request("webhook-");
    missing_id.headers.remove("webhook-id");
    assert_eq!(
        gateway.verify_delivery(&missing_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
    let mut missing_signature = official_request("webhook-");
    missing_signature.headers.remove("webhook-signature");
    assert_eq!(
        gateway.verify_delivery(&missing_signature).unwrap().verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
}

#[test]
fn bearer_or_path_secret_accepts_each_source_and_hides_all_failures_as_unknown() {
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| 1_700_000_000_000));
    let secret = WebhookSecret::new(b"bearer-test-secret").unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret("bearer", secret))
        .unwrap();

    for (name, value) in [
        ("x-goat-internal-path-secret", "bearer-test-secret"),
        ("authorization", "bEaReR bearer-test-secret"),
        ("x-webhook-secret", "bearer-test-secret"),
    ] {
        let mut headers = BTreeMap::new();
        headers.insert(name.to_owned(), value.to_owned());
        accepted(&gateway, &request("bearer", headers, b"same-body"));
    }
    assert_eq!(gateway.hmac_evaluations(), 3);

    for headers in [
        BTreeMap::new(),
        BTreeMap::from([("authorization".to_owned(), "Bearer wrong".to_owned())]),
        BTreeMap::from([
            (
                "authorization".to_owned(),
                "Bearer bearer-test-secret".to_owned(),
            ),
            ("x-webhook-secret".to_owned(), "wrong".to_owned()),
        ]),
        BTreeMap::from([(
            "authorization".to_owned(),
            "Bearer  bearer-test-secret".to_owned(),
        )]),
        BTreeMap::from([
            (
                "x-webhook-secret".to_owned(),
                "bearer-test-secret".to_owned(),
            ),
            (
                "X-Webhook-Secret".to_owned(),
                "bearer-test-secret".to_owned(),
            ),
        ]),
    ] {
        assert_eq!(
            gateway.verify_delivery(&request("bearer", headers, b"body")),
            Err(WebhookGatewayError::UnknownEndpoint)
        );
    }
    assert_eq!(gateway.hmac_evaluations(), 8);
}

#[test]
fn bearer_or_path_secret_deduplicates_only_delivery_ids() {
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| 1_700_000_000_000));
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
            "bearer",
            WebhookSecret::new(b"bearer-test-secret").unwrap(),
        ))
        .unwrap();
    let base = BTreeMap::from([(
        "x-webhook-secret".to_owned(),
        "bearer-test-secret".to_owned(),
    )]);

    accepted(&gateway, &request("bearer", base.clone(), b"same"));
    accepted(&gateway, &request("bearer", base.clone(), b"same"));

    let mut idempotency = base.clone();
    idempotency.insert("Idempotency-Key".to_owned(), "idem-1".to_owned());
    accepted(&gateway, &request("bearer", idempotency.clone(), b"one"));
    assert_eq!(
        gateway
            .verify_delivery(&request("bearer", idempotency, b"two"))
            .unwrap()
            .verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    let mut webhook_id = base;
    webhook_id.insert("X-Webhook-Id".to_owned(), "webhook-1".to_owned());
    accepted(&gateway, &request("bearer", webhook_id.clone(), b"one"));
    assert_eq!(
        gateway
            .verify_delivery(&request("bearer", webhook_id, b"one"))
            .unwrap()
            .verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}

#[test]
fn body_hmac_fixed_hex_prefixed_and_base64_vectors_ignore_timestamp() {
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| 1_700_000_000_000));
    let secret = WebhookSecret::new(b"body-hmac-secret").unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::body_hmac(
            "hex",
            secret.clone(),
            "x-custom-signature".to_owned(),
            Some("sha256=".to_owned()),
            WebhookSignatureEncoding::Hex,
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::body_hmac(
            "base64",
            secret,
            "x-custom-signature".to_owned(),
            None,
            WebhookSignatureEncoding::Base64,
        ))
        .unwrap();

    let hex = request(
        "hex",
        BTreeMap::from([
            (
                "x-custom-signature".to_owned(),
                "sha256=8f2b1b8297c6a883488525b2261e6725e5679c63fd52c4c8069f61d1ad353ce8"
                    .to_owned(),
            ),
            ("x-webhook-timestamp".to_owned(), "ignored".to_owned()),
        ]),
        br#"{"ok":true}"#,
    );
    accepted(&gateway, &hex);
    assert_eq!(
        gateway.verify_delivery(&hex).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    accepted(
        &gateway,
        &request(
            "base64",
            BTreeMap::from([(
                "x-custom-signature".to_owned(),
                "jysbgpfGqINIhSWyJh5nJeVnnGP9UsTIBp9h0a01POg=".to_owned(),
            )]),
            br#"{"ok":true}"#,
        ),
    );
}

#[test]
fn event_type_spoof_is_stripped_and_standard_body_type_is_persisted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.sqlite");
    let gateway =
        WebhookIngressGateway::open_sqlite_with_clock(&path, Arc::new(|| OFFICIAL_NOW_MS)).unwrap();
    let secret = decode_standard_webhooks_secret(OFFICIAL_SECRET).unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::standard_webhooks(
            "standard",
            secret.clone(),
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
            "bearer",
            WebhookSecret::new(b"event-secret").unwrap(),
        ))
        .unwrap();

    let body = br#"{"type":"invoice.paid"}"#;
    let mut standard = standard_request("standard", &secret, "msg_event", OFFICIAL_TIMESTAMP, body);
    standard
        .headers
        .insert("X-Goat-Event-Type".to_owned(), "spoofed".to_owned());
    accepted(&gateway, &standard);

    let bearer = request(
        "bearer",
        BTreeMap::from([
            ("x-webhook-secret".to_owned(), "event-secret".to_owned()),
            ("x-goat-event-type".to_owned(), "spoofed".to_owned()),
        ]),
        br#"{"type":"must.not.propagate"}"#,
    );
    accepted(&gateway, &bearer);
    accepted(&gateway, &bearer);

    let store = GatewayStore::open(&path).unwrap();
    let pending = store.pending_webhooks(10).unwrap();
    let standard = pending
        .iter()
        .find(|delivery| delivery.webhook_id == "standard")
        .unwrap();
    assert_eq!(
        standard
            .headers
            .get("x-goat-event-type")
            .map(String::as_str),
        Some("invoice.paid")
    );
    let bearer = pending
        .iter()
        .find(|delivery| delivery.webhook_id == "bearer")
        .unwrap();
    assert!(!bearer.headers.contains_key("x-goat-event-type"));
}

#[test]
fn new_scheme_store_rows_round_trip_and_unknown_modes_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roundtrip.sqlite");
    let gateway = WebhookIngressGateway::open_sqlite(&path).unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::body_hmac(
            "body",
            WebhookSecret::new(b"body-secret").unwrap(),
            "x-body-signature".to_owned(),
            Some("v1=".to_owned()),
            WebhookSignatureEncoding::Hex,
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::standard_webhooks(
            "standard",
            WebhookSecret::new(b"standard-secret").unwrap(),
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
            "bearer",
            WebhookSecret::new(b"bearer-secret").unwrap(),
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::github(
            "github",
            WebhookSecret::new(b"github-secret").unwrap(),
        ))
        .unwrap();

    let loaded = GatewayStore::open(&path)
        .unwrap()
        .load_webhook_endpoints()
        .unwrap();
    assert_eq!(loaded.len(), 4);
    for endpoint in loaded
        .iter()
        .filter(|endpoint| endpoint.scheme != WebhookAuthScheme::GitHub)
    {
        let mut legacy = (*endpoint).clone();
        legacy.scheme = WebhookAuthScheme::Standard;
        validate_endpoint(&legacy).expect("new scheme row must be legacy-valid");
    }
    drop(gateway);

    let reopened = WebhookIngressGateway::open_sqlite(&path).unwrap();
    assert_eq!(
        reopened.get_scheme("body"),
        Some(WebhookAuthScheme::BodyHmac)
    );
    assert_eq!(
        reopened.get_scheme("standard"),
        Some(WebhookAuthScheme::StandardWebhooks)
    );
    assert_eq!(
        reopened.get_scheme("bearer"),
        Some(WebhookAuthScheme::BearerOrPathSecret)
    );
    assert_eq!(
        reopened.get_scheme("github"),
        Some(WebhookAuthScheme::GitHub)
    );
    drop(reopened);

    let conn = rusqlite::Connection::open(&path).unwrap();
    let rows: Vec<(String, String, Option<String>)> = conn
        .prepare("SELECT webhook_id, scheme, auth_mode FROM webhook_endpoints")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(rows.iter().any(|(id, scheme, mode)| {
        id == "body" && scheme == "standard" && mode.as_deref() == Some("body_hmac")
    }));
    assert!(
        rows.iter()
            .any(|(id, scheme, mode)| { id == "github" && scheme == "github" && mode.is_none() })
    );
    conn.execute(
        "UPDATE webhook_endpoints SET auth_mode = 'future_mode' WHERE webhook_id = 'standard'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE webhook_endpoints SET scheme = 'future_scheme' WHERE webhook_id = 'body'",
        [],
    )
    .unwrap();
    drop(conn);

    let reopened = WebhookIngressGateway::open_sqlite(&path).unwrap();
    assert_eq!(reopened.endpoint_ids(), vec!["bearer", "github"]);
}

#[test]
fn new_scheme_replay_expirations_are_persisted_independently() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retention.sqlite");
    let now_ms = OFFICIAL_NOW_MS;
    let gateway =
        WebhookIngressGateway::open_sqlite_with_clock(&path, Arc::new(move || now_ms)).unwrap();
    let standard_secret = decode_standard_webhooks_secret(OFFICIAL_SECRET).unwrap();
    let body_secret = WebhookSecret::new(b"body-secret").unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::body_hmac(
            "body",
            body_secret.clone(),
            "x-signature".to_owned(),
            None,
            WebhookSignatureEncoding::Base64,
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::standard_webhooks(
            "standard",
            standard_secret.clone(),
        ))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
            "bearer",
            WebhookSecret::new(b"bearer-secret").unwrap(),
        ))
        .unwrap();

    let body = b"body";
    let signature = compute_webhook_signature(
        &body_secret,
        None,
        body,
        WebhookSignatureEncoding::Base64,
        None,
    );
    accepted(
        &gateway,
        &request(
            "body",
            BTreeMap::from([
                ("x-signature".to_owned(), signature),
                ("Idempotency-Key".to_owned(), "body-id".to_owned()),
            ]),
            body,
        ),
    );
    accepted(
        &gateway,
        &standard_request(
            "standard",
            &standard_secret,
            "msg_retention",
            OFFICIAL_TIMESTAMP,
            b"standard",
        ),
    );
    accepted(
        &gateway,
        &request(
            "bearer",
            BTreeMap::from([
                ("x-webhook-secret".to_owned(), "bearer-secret".to_owned()),
                ("X-Webhook-Id".to_owned(), "bearer-id".to_owned()),
            ]),
            b"bearer",
        ),
    );

    let conn = rusqlite::Connection::open(&path).unwrap();
    let rows: Vec<(String, String, i64)> = conn
        .prepare("SELECT webhook_id, replay_key, expires_at_ms FROM webhook_replay_nonces")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let expiry = |webhook_id: &str, id_key: Option<&str>| {
        rows.iter()
            .find(|(id, key, _)| {
                id == webhook_id
                    && id_key.map_or_else(|| key.starts_with("sha256:"), |id| key == id)
            })
            .map(|(_, _, expires)| *expires as u64)
            .unwrap()
    };
    assert_eq!(
        expiry("body", None),
        now_ms + GITHUB_REPLAY_RETENTION_SECS * 1000
    );
    assert_eq!(expiry("body", Some("id:body-id")), now_ms + 86_400_000);
    assert_eq!(expiry("standard", None), now_ms + 361_000);
    assert_eq!(
        expiry("standard", Some("id:msg_retention")),
        now_ms + 86_400_000
    );
    assert_eq!(expiry("bearer", Some("id:bearer-id")), now_ms + 86_400_000);
    assert_eq!(rows.iter().filter(|(id, _, _)| id == "bearer").count(), 1);
}

#[test]
fn sync_endpoint_reuses_or_replaces_secrets_and_lists_ids() {
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| 1_700_000_000_000));
    let original = WebhookEndpoint::body_hmac(
        "sync",
        WebhookSecret::new(b"old-secret").unwrap(),
        "x-signature".to_owned(),
        Some("sha256=".to_owned()),
        WebhookSignatureEncoding::Hex,
    );
    let spec = WebhookEndpointSpec {
        config: original.config.clone(),
        scheme: original.scheme,
        timestamp_in_signed_payload: original.timestamp_in_signed_payload,
    };
    assert_eq!(
        gateway.sync_endpoint(spec.clone(), None),
        Err(WebhookGatewayError::MissingSecret)
    );
    gateway.register_endpoint(original).unwrap();
    gateway.sync_endpoint(spec, None).unwrap();
    assert_eq!(gateway.endpoint_ids(), vec!["sync"]);

    let body = b"sync-body";
    let make_request = |secret: &WebhookSecret| {
        request(
            "sync",
            BTreeMap::from([(
                "x-signature".to_owned(),
                compute_webhook_signature(
                    secret,
                    None,
                    body,
                    WebhookSignatureEncoding::Hex,
                    Some("sha256="),
                ),
            )]),
            body,
        )
    };
    accepted(
        &gateway,
        &make_request(&WebhookSecret::new(b"old-secret").unwrap()),
    );

    let spec = WebhookEndpointSpec {
        config: gateway.get_config("sync").unwrap(),
        scheme: WebhookAuthScheme::BodyHmac,
        timestamp_in_signed_payload: false,
    };
    gateway
        .sync_endpoint(spec, Some(WebhookSecret::new(b"new-secret").unwrap()))
        .unwrap();
    accepted(
        &gateway,
        &make_request(&WebhookSecret::new(b"new-secret").unwrap()),
    );
}

#[test]
fn standard_secret_decoding_and_debug_decision_output_never_expose_secrets() {
    assert_eq!(
        decode_standard_webhooks_secret(OFFICIAL_SECRET)
            .unwrap()
            .as_bytes(),
        BASE64_STANDARD
            .decode("MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw")
            .unwrap()
    );
    for invalid in ["", "whsec_", "not base64"] {
        assert_eq!(
            decode_standard_webhooks_secret(invalid).unwrap_err(),
            WebhookGatewayError::InvalidConfig(
                "standard webhooks secret must be base64, optionally prefixed whsec_"
            )
        );
    }

    let raw = "never-print-this-token";
    let secret = WebhookSecret::new(raw).unwrap();
    let endpoint = WebhookEndpoint::bearer_or_path_secret("bearer", secret.clone());
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| 1_700_000_000_000));
    gateway.register_endpoint(endpoint.clone()).unwrap();
    let req = request(
        "bearer",
        BTreeMap::from([("x-webhook-secret".to_owned(), raw.to_owned())]),
        b"body",
    );
    let decision = accepted(&gateway, &req);
    let rendered = format!(
        "{endpoint:?} {secret:?} {req:?} {}",
        serde_json::to_string(&decision).unwrap()
    );
    assert!(!rendered.contains(raw));
}

mod url_secrets {
    use std::sync::Arc;

    use super::super::*;
    use crate::gateway::store::GatewayStore;

    const URL_SECRET: &str = "routine-url-secret-0001";

    fn open(dir: &std::path::Path) -> (Arc<GatewayStore>, WebhookIngressGateway) {
        let store = Arc::new(GatewayStore::open(dir.join("g.sqlite")).unwrap());
        let gw = WebhookIngressGateway::with_store(Arc::new(|| 1_000_000), store.clone()).unwrap();
        (store, gw)
    }

    fn secret_files(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir.join("g.sqlite-secrets"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("webhook-")
            })
            .count()
    }

    fn deliver(
        gw: &WebhookIngressGateway,
        path_secret: Option<&str>,
        body: &[u8],
    ) -> Result<WebhookIngressVerdict, WebhookGatewayError> {
        let key = WebhookSecret::new(b"key".to_vec()).unwrap();
        let signature = compute_github_signature(&key, body);
        let headers = [("x-hub-signature-256", Some(signature.as_str()))];
        let request = inbound_request(
            "sched_1".into(),
            path_secret.map(str::to_owned),
            headers,
            None,
            body.to_vec(),
        )
        .unwrap();
        gw.verify_delivery(&request).map(|d| d.verdict)
    }

    fn endpoint() -> WebhookEndpoint {
        WebhookEndpoint::github("sched_1", WebhookSecret::new(b"key".to_vec()).unwrap())
    }

    #[test]
    fn a_routine_save_and_a_restart_keep_it_and_every_removal_drops_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (store, gw) = open(dir.path());
        gw.register_endpoint(
            endpoint().with_url_secret(Some(WebhookUrlSecret::new(URL_SECRET).unwrap())),
        )
        .unwrap();
        assert_eq!(secret_files(dir.path()), 2);
        // What a routine save does: it rebuilds the endpoint and knows nothing of the URL secret.
        let WebhookEndpoint {
            config,
            scheme,
            timestamp_in_signed_payload,
            ..
        } = endpoint();
        gw.sync_endpoint(
            WebhookEndpointSpec {
                config,
                scheme,
                timestamp_in_signed_payload,
            },
            None,
        )
        .unwrap();
        assert!(gw.get_config("sched_1").unwrap().url_secret_required);
        assert_eq!(secret_files(dir.path()), 2, "replaced files are removed");
        drop(gw);
        let gw = WebhookIngressGateway::with_store(Arc::new(|| 1_000_000), store).unwrap();
        assert_eq!(
            deliver(&gw, None, b"{}"),
            Err(WebhookGatewayError::UnknownEndpoint)
        );
        assert_eq!(
            deliver(&gw, Some(URL_SECRET), b"{}"),
            Ok(WebhookIngressVerdict::Accepted)
        );
        // An explicit registration without one drops it.
        gw.register_endpoint(endpoint()).unwrap();
        assert_eq!(secret_files(dir.path()), 1);
        assert_eq!(
            deliver(&gw, None, b"{\"n\":2}"),
            Ok(WebhookIngressVerdict::Accepted)
        );
        gw.register_endpoint(
            endpoint().with_url_secret(Some(WebhookUrlSecret::new(URL_SECRET).unwrap())),
        )
        .unwrap();
        assert!(gw.remove_endpoint("sched_1").unwrap());
        assert_eq!(secret_files(dir.path()), 0);
    }

    #[test]
    fn approval_text_never_shows_a_declared_secret() {
        let dir = tempfile::tempdir().unwrap();
        let (store, gw) = open(dir.path());
        gw.register_endpoint(
            endpoint().with_url_secret(Some(WebhookUrlSecret::new(URL_SECRET).unwrap())),
        )
        .unwrap();
        let values = Arc::new(ApprovalValues::default());
        // One loaded from the store before the host's registry is attached, then a change while it is.
        let gw = WebhookIngressGateway::with_store(Arc::new(|| 1_000_000), store)
            .unwrap()
            .with_approval_values(values.clone());
        assert!(values.occurs_in(URL_SECRET));
        gw.register_endpoint(endpoint().with_url_secret(Some(
            WebhookUrlSecret::new("routine-url-secret-0002").unwrap(),
        )))
        .unwrap();
        assert!(!values.occurs_in(URL_SECRET));
        assert!(
            !values
                .redact("POST /v1/hooks/sched_1/routine-url-secret-0002")
                .contains("0002")
        );
        gw.remove_endpoint("sched_1").unwrap();
        assert!(values.is_empty());
    }

    #[test]
    fn a_lost_secret_file_refuses_deliveries_instead_of_dropping_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let (_store, gw) = open(dir.path());
        gw.register_endpoint(
            endpoint().with_url_secret(Some(WebhookUrlSecret::new(URL_SECRET).unwrap())),
        )
        .unwrap();
        for entry in std::fs::read_dir(dir.path().join("g.sqlite-secrets")).unwrap() {
            let path = entry.unwrap().path();
            if path.to_string_lossy().contains("webhook-url-") {
                std::fs::remove_file(path).unwrap();
            }
        }
        for sent in [None, Some(URL_SECRET)] {
            assert_eq!(
                deliver(&gw, sent, b"{}"),
                Err(WebhookGatewayError::Storage("corrupt_data"))
            );
        }
    }

    #[test]
    fn the_hosts_own_route_still_takes_a_signed_routines_url_token() {
        let dir = tempfile::tempdir().unwrap();
        let (_store, gw) = open(dir.path());
        gw.register_endpoint(endpoint()).unwrap();
        assert_eq!(
            deliver(&gw, Some("any-routine-token-here"), b"{}"),
            Ok(WebhookIngressVerdict::Accepted)
        );
    }

    #[test]
    fn a_registration_declares_the_secret_and_its_flag_together() {
        let body = |extra: &str| {
            format!(
                r#"{{"config":{{"webhookId":"w","signatureHeader":"x-sig","timestampHeader":"x-ts","encoding":"hex","replayWindowSecs":300,"maxPayloadBytes":1024,"rateLimitPerMinute":60,"held":false{extra}"#
            )
        };
        let plain = parse_registration(body(r#"},"secret":"s"}"#).as_bytes()).unwrap();
        assert!(!plain.config.url_secret_required && plain.url_secret.is_none());
        let declared = parse_registration(
            body(&format!(r#"}},"secret":"s","urlSecret":"{URL_SECRET}"}}"#)).as_bytes(),
        )
        .unwrap();
        assert!(declared.config.url_secret_required);
        assert_eq!(declared.url_secret.unwrap().expose(), URL_SECRET);
        for refused in [
            r#","urlSecretRequired":true},"secret":"s"}"#,
            r#"},"secret":"s","urlSecret":"short"}"#,
            r#"},"secret":"s","urlSecret":"has/a/slash/in/the/value"}"#,
            r#"},"secret":""}"#,
            r#"},"secret":"s","unknown":1}"#,
        ] {
            assert!(
                parse_registration(body(refused).as_bytes()).is_err(),
                "{refused}"
            );
        }
        let path_secret = WebhookEndpoint::bearer_or_path_secret(
            "w",
            WebhookSecret::new(b"token".to_vec()).unwrap(),
        )
        .with_url_secret(Some(WebhookUrlSecret::new(URL_SECRET).unwrap()));
        assert!(validate_endpoint(&path_secret).is_err());
    }
}
