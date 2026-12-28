use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::WebhookSignatureEncoding;
use goat2_host_core::gateway::webhooks::{
    WebhookEndpoint, WebhookSecret, compute_github_signature, compute_slack_signature,
    compute_webhook_signature,
};

use super::*;

const START_MS: u64 = 1_764_624_000_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const BODY: &[u8] = br#"{"type":"event_callback"}"#;
const TOKEN: &str = "routine-url-token-0123456789";

struct Hub {
    _dir: tempfile::TempDir,
    store: Arc<GatewayStore>,
    ingress: WebhookIngressGateway,
    kept: KeptDeliveries,
    now: Arc<AtomicU64>,
    secret: WebhookSecret,
}

impl Hub {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
        let now = Arc::new(AtomicU64::new(START_MS));
        let clock = Arc::clone(&now);
        let ingress = WebhookIngressGateway::with_store(
            Arc::new(move || clock.load(Ordering::SeqCst)),
            Arc::clone(&store),
        )
        .unwrap();
        let secret = WebhookSecret::new(b"signing-secret-0123456789".to_vec()).unwrap();
        store
            .relay_offers()
            .set([("hooks.example.com".to_owned(), 640 << 10)].into());
        let hub = Hub {
            _dir: dir,
            store,
            ingress,
            kept: KeptDeliveries::default(),
            now,
            secret,
        };
        let token = WebhookSecret::new(TOKEN.as_bytes().to_vec()).unwrap();
        for endpoint in [
            WebhookEndpoint::slack("slack", hub.secret.clone()),
            WebhookEndpoint::github("github", hub.secret.clone()),
            WebhookEndpoint::standard_webhooks("standard", hub.secret.clone()),
            WebhookEndpoint::bearer_or_path_secret("url-token", token),
        ] {
            let id = endpoint.config.webhook_id.clone();
            hub.ingress.register_endpoint(endpoint).unwrap();
            hub.store.open_public_route(&id, true, false).unwrap();
        }
        hub
    }

    /// The relay received it now, signed now.
    fn delivery(&self, webhook: &str) -> PublicWebhookDelivery {
        let at_ms = self.now.load(Ordering::SeqCst);
        let at = (at_ms / 1000).to_string();
        let headers: Vec<(&str, String)> = match webhook {
            "slack" => vec![
                ("x-slack-request-timestamp", at.clone()),
                (
                    "x-slack-signature",
                    compute_slack_signature(&self.secret, &at, BODY),
                ),
            ],
            "github" => vec![(
                "x-hub-signature-256",
                compute_github_signature(&self.secret, BODY),
            )],
            "standard" => vec![
                ("webhook-id", "msg_1".into()),
                ("webhook-timestamp", at.clone()),
                (
                    "webhook-signature",
                    compute_webhook_signature(
                        &self.secret,
                        Some(&format!("msg_1.{at}")),
                        BODY,
                        WebhookSignatureEncoding::Base64,
                        Some("v1,"),
                    ),
                ),
            ],
            _ => vec![],
        };
        PublicWebhookDelivery {
            webhook_id: webhook.into(),
            hub_epoch: 1,
            url_secret: (webhook == "url-token").then(|| TOKEN.into()),
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect::<BTreeMap<_, _>>(),
            path: format!("/v1/hooks/{webhook}"),
            query: String::new(),
            body_b64: URL_SAFE_NO_PAD.encode(BODY),
            peer_ip: "198.51.100.7".into(),
            received_at_ms: at_ms,
        }
    }

    fn pass(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    fn store(&self, delivery: &PublicWebhookDelivery, id: &str) -> WebhookEdgeAck {
        let now = self.now.load(Ordering::SeqCst);
        self.kept
            .store(&self.ingress, &self.store, delivery.clone(), id, now)
            .0
    }

    fn pending(&self) -> usize {
        self.store.pending_webhooks(1000).unwrap().len()
    }
}

const ALL: [&str; 4] = ["slack", "github", "standard", "url-token"];

/// The sender has a success already, so a delivery that comes days later has to count, whatever its signature says about
/// the time.
#[test]
fn a_delivery_kept_for_days_is_stored_once_under_every_scheme() {
    let hub = Hub::new();
    let sent = ALL.map(|webhook| hub.delivery(webhook));
    hub.pass(71 * HOUR_MS);
    // As a live one it would be refused by now.
    let live = handle_relay_delivery(&hub.ingress, &hub.store, &sent[0]).0;
    assert_eq!(live, WebhookEdgeAck::Rejected(400));
    for delivery in &sent {
        let id = format!("whbuf-{}", delivery.webhook_id);
        let webhook = &delivery.webhook_id;
        assert_eq!(
            hub.store(delivery, &id),
            WebhookEdgeAck::Stored,
            "{webhook}"
        );
        assert_eq!(hub.store(delivery, &id), WebhookEdgeAck::Duplicate);
    }
    assert_eq!(hub.pending(), 4);
    let slack = hub.store.pending_webhooks(1).unwrap().remove(0);
    assert_eq!(slack.received_at_ms, START_MS, "when it was sent");
    // The answer was lost, the scheduler ran them all, and the relay comes back with them more than a day later, after
    // the endpoint's own replay keys are gone.
    for row in hub.store.pending_webhooks(10).unwrap() {
        hub.store.complete_webhook(&row.delivery_id).unwrap();
    }
    hub.pass(30 * HOUR_MS);
    let fresh = hub.delivery("slack");
    let live = handle_relay_delivery(&hub.ingress, &hub.store, &fresh).0;
    assert_eq!(live, WebhookEdgeAck::Stored);
    for delivery in &mut sent.clone() {
        let id = format!("whbuf-{}", delivery.webhook_id);
        // Its own time limit does not hide a repeat.
        delivery.received_at_ms = hub.now.load(Ordering::SeqCst) - 70 * HOUR_MS;
        assert_eq!(hub.store(delivery, &id), WebhookEdgeAck::Duplicate);
    }
    assert_eq!(hub.pending(), 1);
}

#[test]
fn two_requests_with_only_a_url_token_are_two_deliveries() {
    let hub = Hub::new();
    let one = hub.delivery("url-token");
    assert_eq!(hub.store(&one, "whbuf-1"), WebhookEdgeAck::Stored);
    assert_eq!(hub.store(&one, "whbuf-2"), WebhookEdgeAck::Stored);
    // A sender that names its delivery is believed over the relay.
    let mut named = one.clone();
    named
        .headers
        .insert("idempotency-key".into(), "order-7".into());
    assert_eq!(hub.store(&named, "whbuf-3"), WebhookEdgeAck::Stored);
    assert_eq!(hub.store(&named, "whbuf-4"), WebhookEdgeAck::Duplicate);
    assert_eq!(hub.pending(), 3);
}

#[test]
fn arrival_does_not_open_a_door() {
    let hub = Hub::new();
    // Signed too long before the relay received it.
    let mut stale = hub.delivery("slack");
    stale.received_at_ms += HOUR_MS;
    hub.pass(2 * HOUR_MS);
    assert_eq!(hub.store(&stale, "whbuf-1"), WebhookEdgeAck::Rejected(400));
    // A time no relay can have received it at.
    let mut wrong = hub.delivery("slack");
    wrong.received_at_ms += HOUR_MS;
    assert_eq!(hub.store(&wrong, "whbuf-2"), WebhookEdgeAck::Rejected(400));
    let old = hub.delivery("slack");
    hub.pass(73 * HOUR_MS);
    assert_eq!(hub.store(&old, "whbuf-3"), WebhookEdgeAck::Rejected(400));
    // Forged, for a webhook without an address, and with an id that is none.
    let mut forged = hub.delivery("slack");
    forged.body_b64 = URL_SAFE_NO_PAD.encode(b"{}");
    assert_eq!(hub.store(&forged, "whbuf-4"), WebhookEdgeAck::Rejected(401));
    let good = hub.delivery("slack");
    assert_eq!(hub.store(&good, "no id"), WebhookEdgeAck::Rejected(400));
    hub.store.close_public_route("slack").unwrap();
    assert_eq!(hub.store(&good, "whbuf-5"), WebhookEdgeAck::Rejected(404));
    // The relay still has the address before a rotation: it keeps the delivery until it learns the new one.
    hub.store.open_public_route("slack", true, false).unwrap();
    assert_eq!(hub.store(&good, "whbuf-6"), WebhookEdgeAck::HubOffline);
    assert_eq!(hub.pending(), 0);
}

#[test]
fn a_backlog_keeps_to_the_endpoints_rate_limit() {
    let hub = Hub::new();
    for webhook in ["slack", "url-token"] {
        let mut stored = 0;
        for n in 0..100 {
            let mut delivery = hub.delivery(webhook);
            if webhook == "slack" {
                // Every signature its own second.
                hub.pass(1);
                let at = (START_MS / 1000 + n).to_string();
                delivery.headers.insert(
                    "x-slack-signature".into(),
                    compute_slack_signature(&hub.secret, &at, BODY),
                );
                delivery
                    .headers
                    .insert("x-slack-request-timestamp".into(), at);
                delivery.received_at_ms = START_MS + n * 1000;
            }
            match hub.store(&delivery, &format!("whbuf-{webhook}-{n}")) {
                WebhookEdgeAck::Stored => stored += 1,
                ack => assert_eq!(ack, WebhookEdgeAck::Rejected(429)),
            }
        }
        assert_eq!(stored, 60, "{webhook}");
    }
    hub.pass(MINUTE_MS);
    let next = hub.delivery("slack");
    assert_eq!(hub.store(&next, "whbuf-later"), WebhookEdgeAck::Stored);
}
