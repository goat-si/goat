//! Regressions of the ingress hardening: one budget per webhook whatever route a delivery takes, the relay told of a
//! deletion at once, and Slack's address check that must never start a run.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::WebhookIngressVerdict as Verdict;

use super::*;

pub(super) const NOW_MS: u64 = 1_700_000_000_000;

pub(super) fn store() -> (tempfile::TempDir, Arc<GatewayStore>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    (dir, store)
}

pub(super) fn gateway(store: &Arc<GatewayStore>) -> WebhookIngressGateway {
    WebhookIngressGateway::with_store(Arc::new(|| NOW_MS), Arc::clone(store)).unwrap()
}

fn secret() -> WebhookSecret {
    WebhookSecret::new(b"hardening-signing-secret".to_vec()).unwrap()
}

pub(super) fn github(webhook_id: &str, delivery: &str, body: &[u8]) -> InboundWebhookRequest {
    let headers = BTreeMap::from([
        (
            "x-hub-signature-256".to_owned(),
            compute_github_signature(&secret(), body),
        ),
        ("x-github-delivery".to_owned(), delivery.to_owned()),
    ]);
    InboundWebhookRequest::new(webhook_id, headers, body.to_vec())
}

fn verdict(gateway: &WebhookIngressGateway, request: &InboundWebhookRequest) -> Verdict {
    gateway.verify_delivery(request).unwrap().verdict
}

#[test]
fn two_gateways_over_one_store_share_the_rate_budget() {
    let (_dir, store) = store();
    let (main, listener) = (gateway(&store), gateway(&store));
    let mut endpoint = WebhookEndpoint::github("wh", secret());
    endpoint.config.rate_limit_per_minute = 2;
    main.register_endpoint(endpoint).unwrap();
    assert_eq!(verdict(&main, &github("wh", "a", b"1")), Verdict::Accepted);
    assert_eq!(
        verdict(&listener, &github("wh", "b", b"2")),
        Verdict::Accepted
    );
    for gateway in [&main, &listener] {
        assert_eq!(
            verdict(gateway, &github("wh", "c", b"3")),
            Verdict::RejectedRateLimited
        );
    }
}

#[test]
fn a_delivery_that_was_not_stored_takes_no_place_in_the_rate_budget() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    let mut endpoint = WebhookEndpoint::github("wh", secret());
    endpoint.config.rate_limit_per_minute = 1;
    gateway.register_endpoint(endpoint).unwrap();
    let request = github("wh", "a", b"1");
    store.fence_webhook_for_export("wh", "transfer").unwrap();
    for _ in 0..2 {
        assert_eq!(
            gateway.verify_delivery(&request),
            Err(WebhookGatewayError::Storage("webhook_migrating"))
        );
    }
    store
        .release_webhook_export_fence("wh", "transfer")
        .unwrap();
    assert_eq!(verdict(&gateway, &request), Verdict::Accepted);
    assert_eq!(
        verdict(&gateway, &github("wh", "b", b"2")),
        Verdict::RejectedRateLimited
    );
}

#[test]
fn two_gateways_over_one_store_share_the_failed_sender_window() {
    let (_dir, store) = store();
    let main = gateway(&store).with_unauth_ip_rate_limit(2);
    let listener = gateway(&store).with_unauth_ip_rate_limit(2);
    main.register_endpoint(WebhookEndpoint::github("wh", secret()))
        .unwrap();
    let mut forged = github("wh", "a", b"1").with_source_ip("203.0.113.9");
    forged.body = b"changed".to_vec();
    assert_eq!(verdict(&main, &forged), Verdict::RejectedInvalidSignature);
    assert_eq!(
        verdict(&listener, &forged),
        Verdict::RejectedInvalidSignature
    );
    assert_eq!(verdict(&main, &forged), Verdict::RejectedRateLimited);
    assert_eq!(verdict(&listener, &forged), Verdict::RejectedRateLimited);
}

#[test]
fn deleting_an_endpoint_tells_the_relay_at_once() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret()))
        .unwrap();
    let mut changed = store.relay_offers().routes_changed();
    changed.mark_unchanged();
    assert!(gateway.remove_endpoint("wh").unwrap());
    assert!(changed.has_changed().unwrap());
}

pub(super) fn slack(body: &[u8], content_type: &str) -> InboundWebhookRequest {
    let timestamp = (NOW_MS / 1000).to_string();
    let headers = BTreeMap::from([
        (
            "x-slack-signature".to_owned(),
            compute_slack_signature(&secret(), &timestamp, body),
        ),
        ("x-slack-request-timestamp".to_owned(), timestamp),
        ("content-type".to_owned(), content_type.to_owned()),
    ]);
    InboundWebhookRequest::new("wh", headers, body.to_vec())
}

#[test]
fn slacks_address_check_is_accepted_without_starting_a_run() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    gateway
        .register_endpoint(WebhookEndpoint::slack("wh", secret()))
        .unwrap();
    let body = br#"{"token":"t","challenge":"3eZbrw1a","type":"url_verification"}"#;
    let request = slack(body, "application/json");
    assert_eq!(verdict(&gateway, &request), Verdict::Accepted);
    assert!(store.pending_webhooks(8).unwrap().is_empty());
}

/// Every reason a registered webhook refuses a request, as its owner reads them. Nothing in them can be used to send.
#[test]
fn refused_requests_are_kept_without_credentials_and_only_for_registered_webhooks() {
    let (dir, store) = store();
    let gateway = gateway(&store);
    let mut endpoint = WebhookEndpoint::github("wh", secret());
    endpoint.config.rate_limit_per_minute = 1;
    endpoint.config.max_payload_bytes = 32;
    gateway.register_endpoint(endpoint).unwrap();
    let token = WebhookSecret::new(b"CANARY-url-token-0001".to_vec()).unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret("url", token))
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::slack("slack", secret()))
        .unwrap();

    let ok = github("wh", "a", b"1");
    assert_eq!(verdict(&gateway, &ok), Verdict::Accepted);
    verdict(&gateway, &ok);
    verdict(&gateway, &github("wh", "b", b"2"));
    verdict(&gateway, &github("wh", "c", &[b'x'; 33]));
    let mut forged = github("wh", "d", b"3");
    forged.body = b"4".to_vec();
    for (name, value) in [
        ("content-type", "application/json; charset=utf-8"),
        ("user-agent", "sender/1 hardening-signing-secret"),
        ("authorization", "Bearer CANARY-authorization"),
        ("x-webhook-secret", "CANARY-secret"),
        ("x-gitlab-token", "CANARY-gitlab"),
        ("stripe-signature", "t=1,v1=CANARY"),
        ("x-forwarded-uri", "/v1/hooks/wh/CANARY-path"),
        ("referer", "https://x.example/v1/hooks/wh/CANARY-path"),
        ("x-goat-internal-path-secret", "CANARY-path"),
    ] {
        forged.headers.insert(name.to_owned(), value.to_owned());
    }
    verdict(&gateway, &forged);
    gateway.set_held("wh", true).unwrap();
    verdict(&gateway, &github("wh", "e", b"5"));

    let rows = store.list_ingress_rejections("wh", 50).unwrap();
    let seen: Vec<_> = rows
        .iter()
        .map(|r| (r.http_status, r.verdict.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (503, "rejected_hold"),
            (401, "rejected_invalid_signature"),
            (413, "rejected_payload_too_large"),
            (429, "rejected_rate_limited"),
            (409, "rejected_replay"),
        ]
    );
    let row = &rows[1];
    assert_eq!(
        (row.method.as_str(), row.body_bytes, row.received_at_ms),
        ("POST", 1, NOW_MS)
    );
    assert_eq!(
        row.content_type.as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(row.redacted_headers["x-github-delivery"], "d");
    assert_eq!(
        row.redacted_headers["x-forwarded-uri"],
        REDACTED_WEBHOOK_CREDENTIAL
    );

    let mut stale = slack(b"{}", "application/json");
    stale.webhook_id = "slack".to_owned();
    stale
        .headers
        .insert("x-slack-request-timestamp".to_owned(), "1".to_owned());
    assert_eq!(
        verdict(&gateway, &stale),
        Verdict::RejectedTimestampOutOfWindow
    );
    assert_eq!(
        store.list_ingress_rejections("slack", 1).unwrap()[0].http_status,
        400
    );

    let mut headers = BTreeMap::new();
    headers.insert(
        "x-goat-internal-path-secret".to_owned(),
        "CANARY-wrong".to_owned(),
    );
    for id in ["url", "made-up"] {
        let request = InboundWebhookRequest::new(id, headers.clone(), Vec::new());
        assert_eq!(
            gateway.receive(&request),
            Err(WebhookGatewayError::UnknownEndpoint)
        );
    }
    let rows = store.list_ingress_rejections("url", 50).unwrap();
    assert_eq!((rows.len(), rows[0].http_status), (1, 404));
    assert_eq!(rows[0].verdict, "rejected_token");
    assert!(
        store
            .list_ingress_rejections("made-up", 50)
            .unwrap()
            .is_empty()
    );

    store.maintain(true);
    let file = std::fs::read(dir.path().join("gateway.sqlite")).unwrap();
    for canary in ["CANARY", "hardening-signing-secret"] {
        assert!(
            !file.windows(canary.len()).any(|w| w == canary.as_bytes()),
            "{canary}"
        );
    }
}

/// A sender that puts a credential into a header whose value is kept.
#[test]
fn a_kept_header_value_never_holds_a_previous_secret_or_a_verify_token() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    let short = WebhookSecret::new(b"short-old".to_vec()).unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", short))
        .unwrap();
    store
        .rotate_with_grace("wh", &secret(), NOW_MS + 1, NOW_MS)
        .unwrap();
    let token = WebhookSecret::new(b"verify-token-0001".to_vec()).unwrap();
    store.set_get_challenge_token("wh", Some(&token)).unwrap();
    drop(token);
    let mut forged = github("wh", "a", b"1");
    forged.body.clear();
    let agent = "sender short-old verify-token-0001 end".to_owned();
    forged.headers.insert("user-agent".to_owned(), agent);
    assert_eq!(
        verdict(&gateway, &forged),
        Verdict::RejectedInvalidSignature
    );
    let row = store.list_ingress_rejections("wh", 1).unwrap().remove(0);
    let agent = &row.redacted_headers["user-agent"];
    assert!(
        agent.starts_with("sender ") && agent.ends_with(" end"),
        "{agent}"
    );
    assert!(
        !agent.contains("short-old") && !agent.contains("verify-token"),
        "{agent}"
    );
}

#[test]
fn the_rejection_log_keeps_the_latest_fifty_and_a_flood_writes_no_more_than_sixty_a_minute() {
    use crate::gateway::store::MAX_REJECTIONS_PER_WEBHOOK;
    let (_dir, store) = store();
    let gateway = gateway(&store);
    for id in ["wh", "other"] {
        gateway
            .register_endpoint(WebhookEndpoint::github(id, secret()))
            .unwrap();
    }
    for n in 0..70 {
        let mut forged = github("wh", &format!("d{n}"), b"1");
        forged.body.clear();
        assert_eq!(
            verdict(&gateway, &forged),
            Verdict::RejectedInvalidSignature
        );
    }
    let rows = store.list_ingress_rejections("wh", 1000).unwrap();
    assert_eq!(rows.len(), MAX_REJECTIONS_PER_WEBHOOK);
    assert_eq!(rows[0].redacted_headers["x-github-delivery"], "d59");
    assert_eq!(rows[49].redacted_headers["x-github-delivery"], "d10");
    let mut forged = github("other", "x", b"1");
    forged.body.clear();
    verdict(&gateway, &forged);
    assert_eq!(store.list_ingress_rejections("other", 50).unwrap().len(), 1);

    gateway.remove_endpoint("wh").unwrap();
    assert!(store.list_ingress_rejections("wh", 50).unwrap().is_empty());
}

#[test]
fn only_slacks_signed_json_check_is_answered() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    gateway
        .register_endpoint(WebhookEndpoint::slack("wh", secret()))
        .unwrap();
    let check = br#"{"token":"t","challenge":"3eZ\"brw1a","type":"url_verification"}"#;
    let receipt = gateway
        .receive(&slack(check, "Application/JSON; charset=utf-8"))
        .unwrap();
    let reply = receipt.challenge.unwrap();
    assert_eq!(reply.content_type, "application/json");
    assert_eq!(reply.body, r#"{"challenge":"3eZ\"brw1a"}"#);

    let mut forged = slack(check, "application/json");
    forged.headers.insert(
        "x-slack-signature".to_owned(),
        format!("v0={}", "0".repeat(64)),
    );
    let receipt = gateway.receive(&forged).unwrap();
    assert_eq!(receipt.decision.verdict, Verdict::RejectedInvalidSignature);
    assert_eq!(receipt.challenge, None);
    assert!(store.pending_webhooks(8).unwrap().is_empty());

    // Everything else is a delivery like any other.
    let long = format!(
        r#"{{"challenge":"{}","type":"url_verification"}}"#,
        "x".repeat(1025)
    );
    let deliveries: [(&[u8], &str); 5] = [
        (check, "application/x-www-form-urlencoded"),
        (
            br#"{"challenge":"","type":"url_verification"}"#,
            "application/json",
        ),
        (
            br#"{"challenge":7,"type":"url_verification"}"#,
            "application/json",
        ),
        (
            br#"{"challenge":"c","type":"event_callback"}"#,
            "application/json",
        ),
        (long.as_bytes(), "application/json"),
    ];
    for (n, (body, content_type)) in deliveries.into_iter().enumerate() {
        let receipt = gateway.receive(&slack(body, content_type)).unwrap();
        assert_eq!(receipt.challenge, None);
        assert_eq!(store.pending_webhooks(8).unwrap().len(), n + 1);
    }
}

#[test]
fn a_get_check_needs_a_verify_token_the_owner_set() {
    const QUERY: &str =
        "hub.mode=subscribe&hub.verify_token=verify-token-0001&hub.challenge=11%2B58";
    let (_dir, store) = store();
    let gateway = gateway(&store);
    let url = WebhookUrlSecret::new("declared-url-secret").unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret()).with_url_secret(Some(url)))
        .unwrap();
    let ask = |path_secret: Option<&str>, query: &str| {
        let path_secret = path_secret.map(str::to_owned);
        let request =
            inbound_request("wh".to_owned(), path_secret, [], Some(query), Vec::new()).unwrap();
        gateway.answer_get_challenge(&request)
    };
    let declared = Some("declared-url-secret");
    let unknown = Err(WebhookGatewayError::UnknownEndpoint);
    assert_eq!(ask(declared, QUERY), unknown);
    assert!(store.list_ingress_rejections("wh", 50).unwrap().is_empty());

    let token = |text: &str| WebhookSecret::new(text.as_bytes().to_vec()).unwrap();
    assert!(
        store
            .set_get_challenge_token("wh", Some(&token("short")))
            .is_err()
    );
    assert!(
        store
            .set_get_challenge_token("made-up", Some(&token("verify-token-0001")))
            .is_err()
    );
    store
        .set_get_challenge_token("wh", Some(&token("verify-token-0001")))
        .unwrap();
    let reply = ask(declared, QUERY).unwrap();
    assert_eq!(
        (reply.content_type, reply.body.as_str()),
        ("text/plain; charset=utf-8", "11+58")
    );

    for query in [
        "",
        "hub.mode=subscribe&hub.verify_token=verify-token-0002&hub.challenge=1",
        "hub.mode=unsubscribe&hub.verify_token=verify-token-0001&hub.challenge=1",
        "hub.mode=subscribe&hub.verify_token=verify-token-0001&hub.challenge=",
        "hub.mode=subscribe&hub.verify_token=verify-token-0001",
        "hub.mode=subscribe&hub.verify_token=no&hub.verify_token=verify-token-0001&hub.challenge=1",
        "hub.mode=subscribe&hub.verify_token=verify-token-0001&hub.challenge=a%0Ab",
    ] {
        assert_eq!(ask(declared, query), unknown, "{query}");
    }
    assert_eq!(ask(None, QUERY), unknown);
    let rows = store.list_ingress_rejections("wh", 50).unwrap();
    assert_eq!(rows.len(), 8);
    assert_eq!((rows[0].method.as_str(), rows[0].http_status), ("GET", 404));
    assert!(!format!("{rows:?}").contains("verify-token"));
    assert!(store.pending_webhooks(8).unwrap().is_empty());

    store.set_get_challenge_token("wh", None).unwrap();
    assert_eq!(ask(declared, QUERY), unknown);
}

#[test]
fn the_outbox_consumer_is_woken_by_every_commit_that_gives_it_work() {
    use std::future::Future as _;
    let (_dir, store) = store();
    let gateway = gateway(&store);
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret()))
        .unwrap();
    let woken = || {
        let notified = std::pin::pin!(store.webhook_enqueued().notified());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        notified.poll(&mut cx).is_ready()
    };
    assert!(!woken());
    let request = github("wh", "a", b"1");
    assert_eq!(verdict(&gateway, &request), Verdict::Accepted);
    assert!(woken());
    assert_eq!(verdict(&gateway, &request), Verdict::RejectedReplay);
    assert!(!woken());
    store.fence_webhook_for_export("wh", "transfer").unwrap();
    assert!(!woken());
    store
        .release_webhook_export_fence("wh", "transfer")
        .unwrap();
    assert!(woken());
    store.promote_webhook_outbox_staging("transfer").unwrap();
    assert!(woken());
}
