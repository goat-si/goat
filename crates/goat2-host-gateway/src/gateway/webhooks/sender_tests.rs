//! The rules of each service. The fixed signatures were computed outside this crate.

use super::hardening_tests::{NOW_MS, gateway, store};
use super::*;
use WebhookIngressVerdict as Verdict;

const STRIPE_SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
const STRIPE_BODY: &[u8] = br#"{ "id":"evt_1Pq", "type":"invoice.paid" }"#;
const STRIPE_SIGNATURE: &str = "10f9ff9f83e8e940302212ba4acf49c37cc676e7d5eacad90ecc99096d470e2a";
/// The same content signed with the key decoded from base64, as Standard Webhooks does.
const DECODED_KEY_SIGNATURE: &str =
    "bebe5a7a11b41d0974765dac60f58055da053308b92d2c06980021e8084d814d";
const LINEAR_SECRET: &str = "lin_wh_test_secret_value";
const LINEAR_BODY: &[u8] =
    br#"{"action":"create","webhookTimestamp":1700000000000,"data":{"title":"caf\u00e9"}}"#;
const LINEAR_SIGNATURE: &str = "6f0e4b3a767be1b57cb4bc80e4025b08c0ed1a4880bb075eaaddc08d24f1a65d";
const VERCEL_SECRET: &str = "vercel_test_secret_value";
const VERCEL_BODY: &[u8] = br#"{"id":"uev_1","type":"deployment.succeeded"}"#;
const VERCEL_SIGNATURE: &str = "7143d021d3844d9a38188c271b5672cf55431f00";

fn secret(text: &str) -> WebhookSecret {
    WebhookSecret::new(text.as_bytes().to_vec()).unwrap()
}

fn sender_gateway(sender: WebhookSender, text: &str) -> WebhookIngressGateway {
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| NOW_MS));
    gateway
        .register_endpoint(WebhookEndpoint::for_sender("wh", sender, secret(text)))
        .unwrap();
    gateway
}

fn deliver(gateway: &WebhookIngressGateway, headers: &[(&str, &str)], body: &[u8]) -> Verdict {
    let headers = (headers.iter())
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    let request = InboundWebhookRequest::new("wh", headers, body.to_vec());
    gateway.verify_delivery(&request).unwrap().verdict
}

fn stripe_v1(timestamp: u64, body: &[u8]) -> String {
    let (key, ts) = (secret(STRIPE_SECRET), timestamp.to_string());
    compute_webhook_signature(&key, Some(&ts), body, WebhookSignatureEncoding::Hex, None)
}

#[test]
fn stripe_takes_any_v1_signature_made_with_the_literal_secret() {
    let zeros = "0".repeat(64);
    for (header, expected) in [
        (
            format!("t=1700000000,v1={STRIPE_SIGNATURE}"),
            Verdict::Accepted,
        ),
        (
            format!("t=1700000000,v1={zeros},v1={STRIPE_SIGNATURE},v0={zeros}"),
            Verdict::Accepted,
        ),
        (
            format!("t=1700000000,v1={STRIPE_SIGNATURE},v1={zeros}"),
            Verdict::Accepted,
        ),
        (
            format!(
                "t=1700000000{},v1={STRIPE_SIGNATURE}",
                format!(",v1={zeros}").repeat(20)
            ),
            Verdict::Accepted,
        ),
        (
            format!("t=1700000000,v0={STRIPE_SIGNATURE}"),
            Verdict::RejectedInvalidSignature,
        ),
        (
            format!("t=1700000000,v1={DECODED_KEY_SIGNATURE}"),
            Verdict::RejectedInvalidSignature,
        ),
        (
            format!("t=1700000001,v1={STRIPE_SIGNATURE}"),
            Verdict::RejectedInvalidSignature,
        ),
        (
            format!("t=1700000000,t=1700000000,v1={STRIPE_SIGNATURE}"),
            Verdict::RejectedInvalidSignature,
        ),
        (
            format!("v1={STRIPE_SIGNATURE}"),
            Verdict::RejectedTimestampOutOfWindow,
        ),
    ] {
        let gateway = sender_gateway(WebhookSender::Stripe, STRIPE_SECRET);
        let sent = [("stripe-signature", header.as_str())];
        assert_eq!(deliver(&gateway, &sent, STRIPE_BODY), expected, "{header}");
    }
}

#[test]
fn stripe_bounds_the_signed_time() {
    let now = NOW_MS / 1000;
    for (timestamp, expected) in [
        (now - 300, Verdict::Accepted),
        (now - 301, Verdict::RejectedTimestampOutOfWindow),
        (now + 60, Verdict::Accepted),
        (now + 61, Verdict::RejectedTimestampOutOfWindow),
    ] {
        let gateway = sender_gateway(WebhookSender::Stripe, STRIPE_SECRET);
        let header = format!("t={timestamp},v1={}", stripe_v1(timestamp, STRIPE_BODY));
        let sent = [("stripe-signature", header.as_str())];
        assert_eq!(
            deliver(&gateway, &sent, STRIPE_BODY),
            expected,
            "{timestamp}"
        );
    }
}

/// While Stripe rolls a secret it sends two signatures. The header is not signed itself, so one of them can be cut out.
#[test]
fn stripe_replays_are_found_without_the_first_signature_and_after_a_retry() {
    let gateway = sender_gateway(WebhookSender::Stripe, STRIPE_SECRET);
    let first = format!("t=1700000000,v1={},v1={STRIPE_SIGNATURE}", "0".repeat(64));
    let cut = format!("t=1700000000,v1={STRIPE_SIGNATURE}");
    let retry = format!("t=1699999990,v1={}", stripe_v1(1_699_999_990, STRIPE_BODY));
    for (header, expected) in [
        (first, Verdict::Accepted),
        (cut, Verdict::RejectedReplay),
        (retry, Verdict::RejectedReplay),
    ] {
        let sent = [("stripe-signature", header.as_str())];
        assert_eq!(deliver(&gateway, &sent, STRIPE_BODY), expected, "{header}");
    }
}

/// The same without an event id in the body, so only the signed content can show the replay.
#[test]
fn a_stripe_replay_is_found_by_its_signed_content_alone() {
    let gateway = sender_gateway(WebhookSender::Stripe, STRIPE_SECRET);
    let good = stripe_v1(NOW_MS / 1000, b"{}");
    let both = format!("t=1700000000,v1={},v1={good}", "0".repeat(64));
    let cut = format!("t=1700000000,v1={good}");
    let sent = [("stripe-signature", both.as_str())];
    assert_eq!(deliver(&gateway, &sent, b"{}"), Verdict::Accepted);
    let sent = [("stripe-signature", cut.as_str())];
    assert_eq!(deliver(&gateway, &sent, b"{}"), Verdict::RejectedReplay);
}

fn linear(gateway: &WebhookIngressGateway, body: &[u8]) -> Verdict {
    let hex = WebhookSignatureEncoding::Hex;
    let signature = compute_webhook_signature(&secret(LINEAR_SECRET), None, body, hex, None);
    let now = NOW_MS.to_string();
    // The header says the delivery is fresh. It is not signed, so it must not count.
    let sent = [
        ("linear-signature", signature.as_str()),
        ("linear-timestamp", &now),
    ];
    deliver(gateway, &sent, body)
}

#[test]
fn linear_trusts_only_the_time_inside_the_signed_body() {
    let gateway = sender_gateway(WebhookSender::Linear, LINEAR_SECRET);
    let sent = [("linear-signature", LINEAR_SIGNATURE)];
    assert_eq!(deliver(&gateway, &sent, LINEAR_BODY), Verdict::Accepted);
    assert_eq!(
        deliver(&gateway, &sent, LINEAR_BODY),
        Verdict::RejectedReplay
    );
    assert_eq!(
        deliver(&gateway, &sent, b"{}"),
        Verdict::RejectedInvalidSignature
    );
    assert_eq!(
        deliver(&gateway, &[], LINEAR_BODY),
        Verdict::RejectedMissingSignature
    );
    let at = |ms: u64| format!(r#"{{"webhookTimestamp":{ms}}}"#).into_bytes();
    for (body, expected) in [
        (at(NOW_MS - 60_000), Verdict::Accepted),
        (at(NOW_MS + 60_000), Verdict::Accepted),
        (at(NOW_MS - 60_001), Verdict::RejectedTimestampOutOfWindow),
        (at(NOW_MS + 60_001), Verdict::RejectedTimestampOutOfWindow),
        (b"{}".to_vec(), Verdict::RejectedTimestampOutOfWindow),
        (b"not json".to_vec(), Verdict::RejectedTimestampOutOfWindow),
    ] {
        assert_eq!(linear(&gateway, &body), expected, "{body:?}");
    }
}

#[test]
fn a_gitlab_token_is_compared_as_it_is_and_proves_no_signature() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    let endpoint =
        WebhookEndpoint::for_sender("wh", WebhookSender::GitLabToken, secret("gl-token"));
    gateway.register_endpoint(endpoint).unwrap();
    let ok = [("x-gitlab-token", "gl-token"), ("idempotency-key", "one")];
    assert_eq!(deliver(&gateway, &ok, b"{}"), Verdict::Accepted);
    assert_eq!(deliver(&gateway, &ok, b"{}"), Verdict::RejectedReplay);
    for wrong in ["gl-toke", "gl-tokens", "GL-TOKEN"] {
        let sent = [("x-gitlab-token", wrong)];
        assert_eq!(
            deliver(&gateway, &sent, b"{}"),
            Verdict::RejectedInvalidSignature
        );
    }
    assert_eq!(
        deliver(&gateway, &[], b"{}"),
        Verdict::RejectedMissingSignature
    );
    let rows = store.pending_webhooks(8).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(
        !store
            .delivery_signature_verified(&rows[0].delivery_id)
            .unwrap()
    );
    assert!(!format!("{:?}", rows[0].headers).contains("gl-token"));
}

/// GitLab 19.1 and later: a whsec_ signing token, and one signature per token while it is being changed.
#[test]
fn a_gitlab_signing_token_is_a_standard_webhooks_secret() {
    let gateway = WebhookIngressGateway::with_clock(Arc::new(|| NOW_MS));
    let key = decode_standard_webhooks_secret(STRIPE_SECRET).unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::standard_webhooks("wh", key.clone()))
        .unwrap();
    let body = br#"{"object_kind":"push"}"#;
    let mut mac = crate::hmac_key::hmac_sha256(key.as_bytes());
    mac.update(b"gl-1.1700000000.");
    mac.update(body);
    let own = BASE64_STANDARD.encode(mac.finalize().into_bytes());
    let signatures = format!("v1,{} v1,{own}", BASE64_STANDARD.encode([0u8; 32]));
    let sent = [
        ("x-gitlab-event", "Push Hook"),
        ("idempotency-key", "gl-1"),
        ("webhook-id", "gl-1"),
        ("webhook-timestamp", "1700000000"),
        ("webhook-signature", signatures.as_str()),
    ];
    assert_eq!(deliver(&gateway, &sent, body), Verdict::Accepted);
}

#[test]
fn vercel_takes_only_a_lowercase_hmac_sha1() {
    let gateway = sender_gateway(WebhookSender::VercelSha1, VERCEL_SECRET);
    let upper = VERCEL_SIGNATURE.to_uppercase();
    // The start of the HMAC-SHA256 of the same body.
    let sha256 = "78db3a32ca7864b98d0618cd5baecc89ea90732a";
    for wrong in [upper.as_str(), sha256, &VERCEL_SIGNATURE[..39]] {
        let sent = [("x-vercel-signature", wrong)];
        assert_eq!(
            deliver(&gateway, &sent, VERCEL_BODY),
            Verdict::RejectedInvalidSignature
        );
    }
    let sent = [("x-vercel-signature", VERCEL_SIGNATURE)];
    assert_eq!(deliver(&gateway, &sent, VERCEL_BODY), Verdict::Accepted);
    assert_eq!(
        deliver(&gateway, &sent, VERCEL_BODY),
        Verdict::RejectedReplay
    );
}

#[test]
fn a_registration_names_the_service_and_a_restart_keeps_it() {
    let (_dir, store) = store();
    let main = gateway(&store);
    for (scheme, sender) in [
        ("stripe", Some(WebhookSender::Stripe)),
        ("linear", Some(WebhookSender::Linear)),
        ("gitlabToken", Some(WebhookSender::GitLabToken)),
        ("vercel", Some(WebhookSender::VercelSha1)),
        ("slack", None),
    ] {
        let mut config = WebhookEndpoint::github(scheme, secret("x")).config;
        config.rate_limit_per_minute = 7;
        let body = serde_json::json!({"config": config, "secret": "a-secret", "scheme": scheme});
        main.administer(body.to_string().as_bytes()).unwrap();
        let loaded = store.load_webhook_endpoint(scheme).unwrap().unwrap();
        assert_eq!(loaded.sender, sender, "{scheme}");
        assert_eq!(loaded.config.rate_limit_per_minute, 7);
    }
    assert_eq!(gateway(&store).endpoint_ids().len(), 5);

    // A save without a secret keeps the stored one and the rules.
    let config = store
        .load_webhook_endpoint("stripe")
        .unwrap()
        .unwrap()
        .config;
    main.sync_sender_endpoint(config, WebhookSender::Stripe, None)
        .unwrap();
    let loaded = store.load_webhook_endpoint("stripe").unwrap().unwrap();
    assert_eq!(loaded.sender, Some(WebhookSender::Stripe));
    assert!(loaded.secret.matches(b"a-secret"));
}

#[test]
fn a_webhook_with_sender_rules_is_not_exported_to_a_hub_that_would_drop_them() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    let endpoint = WebhookEndpoint::for_sender("wh", WebhookSender::Stripe, secret(STRIPE_SECRET));
    gateway.register_endpoint(endpoint).unwrap();
    assert!(store.fence_webhook_for_export("wh", "transfer").is_err());
    // Nothing is left fenced: deliveries go on here.
    let header = format!("t=1700000000,v1={STRIPE_SIGNATURE}");
    let sent = [("stripe-signature", header.as_str())];
    assert_eq!(deliver(&gateway, &sent, STRIPE_BODY), Verdict::Accepted);
}
