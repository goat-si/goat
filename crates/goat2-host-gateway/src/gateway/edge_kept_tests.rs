use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::gateway::store::GatewayStore;
use crate::gateway::transfer::StagedWebhookImport;
use crate::gateway::webhooks::{
    WebhookEndpoint, WebhookSecret, WebhookSender, compute_github_signature,
    compute_slack_signature, compute_webhook_signature,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::WebhookSignatureEncoding;
use goat2_contracts::public_webhook::SealedWebhookSecret;
use hmac::Mac as _;

use super::*;
use WebhookIngressVerdict::{Accepted, RejectedReplay as Replay};

const START_MS: u64 = 1_764_624_000_000;
const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const BODY: &[u8] = br#"{"type":"event_callback"}"#;
const TOKEN: &str = "routine-url-token-0123456789";

struct Hub {
    dir: tempfile::TempDir,
    store: Arc<GatewayStore>,
    ingress: WebhookIngressGateway,
    now: Arc<AtomicU64>,
    secret: WebhookSecret,
}

impl Hub {
    fn new() -> Self {
        let hub = Hub::empty();
        let token = WebhookSecret::new(TOKEN.as_bytes().to_vec()).unwrap();
        for endpoint in [
            WebhookEndpoint::slack("slack", hub.secret.clone()),
            WebhookEndpoint::github("github", hub.secret.clone()),
            WebhookEndpoint::standard_webhooks("standard", hub.secret.clone()),
            WebhookEndpoint::bearer_or_path_secret("url-token", token),
            WebhookEndpoint::for_sender("stripe", WebhookSender::Stripe, hub.secret.clone()),
            WebhookEndpoint::for_sender("linear", WebhookSender::Linear, hub.secret.clone()),
            WebhookEndpoint::for_sender("vercel", WebhookSender::VercelSha1, hub.secret.clone()),
            body_hmac(hub.secret.clone()),
            unsigned_time(hub.secret.clone()),
        ] {
            let id = endpoint.config.webhook_id.clone();
            hub.ingress.register_endpoint(endpoint).unwrap();
            hub.store.open_public_route(&id, true, false).unwrap();
        }
        hub
    }

    /// The Hub's process on this folder.
    fn open(
        dir: &tempfile::TempDir,
        now: &Arc<AtomicU64>,
    ) -> (Arc<GatewayStore>, WebhookIngressGateway) {
        let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
        let clock = Arc::clone(now);
        let ingress = WebhookIngressGateway::with_store(
            Arc::new(move || clock.load(Ordering::SeqCst)),
            Arc::clone(&store),
        )
        .unwrap();
        (store, ingress)
    }

    fn empty() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicU64::new(START_MS));
        let (store, ingress) = Hub::open(&dir, &now);
        let secret = WebhookSecret::new(b"signing-secret-0123456789".to_vec()).unwrap();
        store
            .relay_offers()
            .set([("hooks.example.com".to_owned(), 640 << 10)].into());
        Hub {
            dir,
            store,
            ingress,
            now,
            secret,
        }
    }

    /// The relay received it now, signed now.
    fn delivery(&self, webhook: &str) -> PublicWebhookDelivery {
        self.event(webhook, 1)
    }

    fn event(&self, webhook: &str, n: u32) -> PublicWebhookDelivery {
        let at_ms = self.now.load(Ordering::SeqCst);
        let at = (at_ms / 1000).to_string();
        let sign = |signed: Option<&str>, body: &[u8], encoding, prefix| {
            compute_webhook_signature(&self.secret, signed, body, encoding, prefix)
        };
        let hex = WebhookSignatureEncoding::Hex;
        let body = match webhook {
            "stripe" => format!(r#"{{"id":"evt_{n}"}}"#).into_bytes(),
            "linear" => format!(r#"{{"n":{n},"webhookTimestamp":{at_ms}}}"#).into_bytes(),
            "github" | "vercel" | "body-hmac" | "unsigned-time" => {
                format!(r#"{{"n":{n}}}"#).into_bytes()
            }
            _ => BODY.to_vec(),
        };
        let headers: Vec<(&str, String)> = match webhook {
            "slack" => vec![
                ("x-slack-request-timestamp", at.clone()),
                (
                    "x-slack-signature",
                    compute_slack_signature(&self.secret, &at, &body),
                ),
            ],
            "github" => vec![(
                "x-hub-signature-256",
                compute_github_signature(&self.secret, &body),
            )],
            "standard" => {
                let id = format!("msg_{n}");
                let base64 = WebhookSignatureEncoding::Base64;
                let signature = sign(Some(&format!("{id}.{at}")), &body, base64, Some("v1,"));
                vec![
                    ("webhook-id", id),
                    ("webhook-timestamp", at),
                    ("webhook-signature", signature),
                ]
            }
            "stripe" => vec![(
                "stripe-signature",
                format!("t={at},v1={}", sign(Some(&at), &body, hex, None)),
            )],
            "linear" => vec![("linear-signature", sign(None, &body, hex, None))],
            "body-hmac" => vec![("x-signature", sign(None, &body, hex, None))],
            "unsigned-time" => vec![
                ("x-webhook-timestamp", at),
                ("x-signature", sign(None, &body, hex, None)),
            ],
            "vercel" => {
                let mut mac =
                    hmac::Hmac::<sha1::Sha1>::new_from_slice(self.secret.as_bytes()).unwrap();
                mac.update(&body);
                let tag = mac.finalize().into_bytes();
                let tag = tag.iter().map(|byte| format!("{byte:02x}")).collect();
                vec![("x-vercel-signature", tag)]
            }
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
            body_b64: URL_SAFE_NO_PAD.encode(body),
            peer_ip: "198.51.100.7".into(),
            received_at_ms: at_ms,
        }
    }

    fn live(&self, delivery: &PublicWebhookDelivery) -> WebhookEdgeAck {
        handle_relay_delivery(&self.ingress, &self.store, delivery).0
    }

    /// The same request, sent to this Hub's own address.
    fn direct(&self, delivery: &PublicWebhookDelivery) -> WebhookIngressVerdict {
        let body = URL_SAFE_NO_PAD.decode(&delivery.body_b64).unwrap();
        let id = delivery.webhook_id.clone();
        let request = InboundWebhookRequest::new(id, delivery.headers.clone(), body);
        self.ingress.verify_delivery(&request).unwrap().verdict
    }

    /// The owner gives a webhook a new secret, without a grace for the old one.
    fn replace_secret(&mut self, webhook: &str) {
        self.secret = WebhookSecret::new(b"another-secret-0123456789".to_vec()).unwrap();
        let secret = self.secret.clone();
        let endpoint = match webhook {
            "slack" => WebhookEndpoint::slack(webhook, secret),
            "standard" => WebhookEndpoint::standard_webhooks(webhook, secret),
            "github" => WebhookEndpoint::github(webhook, secret),
            "body-hmac" => body_hmac(secret),
            _ => panic!("no new secret for {webhook}"),
        };
        self.ingress.register_endpoint(endpoint).unwrap();
    }

    /// Move a webhook to another Hub, as a transfer does.
    fn move_to(&self, to: &Hub, webhook: &str) {
        let now = self.now.load(Ordering::SeqCst);
        let moved = self.store.snapshot_webhook(webhook, now).unwrap().unwrap();
        let sealed = SealedWebhookSecret {
            recipient_node_id: "node-b".into(),
            ephemeral_public: "eph".into(),
            nonce: "nonce".into(),
            ciphertext: "ct".into(),
        };
        let import = StagedWebhookImport {
            config: moved.endpoint.config.clone(),
            scheme: moved.endpoint.scheme,
            timestamp_in_signed_payload: moved.endpoint.timestamp_in_signed_payload,
            sealed_secret: sealed,
            sealed_url_secret: None,
            public_route: None,
            replay_nonces: moved.replay_nonces,
            outbox: moved.outbox,
        };
        to.store
            .stage_webhook_transfer(webhook, &import, now)
            .unwrap();
        let secret = &moved.endpoint.secret;
        to.store
            .activate_staged_webhook(webhook, webhook, secret, None, None)
            .unwrap();
        to.store.promote_webhook_outbox_staging(webhook).unwrap();
        to.store.open_public_route(webhook, true, false).unwrap();
    }

    fn pass(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    fn store(&self, delivery: &PublicWebhookDelivery, id: &str) -> WebhookEdgeAck {
        self.answer(delivery, id).0
    }

    fn answer(
        &self,
        delivery: &PublicWebhookDelivery,
        id: &str,
    ) -> (WebhookEdgeAck, Option<&'static str>) {
        let now = self.now.load(Ordering::SeqCst);
        handle_kept_delivery(&self.ingress, &self.store, delivery, id, now)
    }

    fn pending(&self) -> usize {
        self.store.pending_webhooks(1000).unwrap().len()
    }
}

fn body_hmac(secret: WebhookSecret) -> WebhookEndpoint {
    let hex = WebhookSignatureEncoding::Hex;
    WebhookEndpoint::body_hmac("body-hmac", secret, "x-signature".into(), None, hex)
}

/// It checks a time that its signature does not cover.
fn unsigned_time(secret: WebhookSecret) -> WebhookEndpoint {
    let mut config = body_hmac(secret.clone()).config;
    config.webhook_id = "unsigned-time".into();
    WebhookEndpoint::new(config, secret).with_timestamp_in_signed_payload(false)
}

const ALL: [&str; 9] = [
    "slack",
    "github",
    "standard",
    "url-token",
    "stripe",
    "linear",
    "vercel",
    "body-hmac",
    "unsigned-time",
];
/// Those whose signature holds forever.
const UNTIMED: [&str; 3] = ["github", "vercel", "body-hmac"];
/// The Hub can not tell whether it ran. The relay must not take this for an answer about the delivery.
const MAY_HAVE_RUN: (WebhookEdgeAck, Option<&str>) =
    (WebhookEdgeAck::Rejected(503), Some("may_have_run"));
/// Those whose signature holds only for a while.
const TIMED: [&str; 4] = ["slack", "standard", "stripe", "linear"];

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
    assert_eq!(hub.pending(), ALL.len());
    let slack = hub.store.pending_webhooks(1).unwrap().remove(0);
    assert_eq!(slack.received_at_ms, START_MS, "when it was sent");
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

fn run_everything(hub: &Hub) {
    for row in hub.store.pending_webhooks(1000).unwrap() {
        hub.store.complete_webhook(&row.delivery_id).unwrap();
    }
}

/// Storing it and remembering it is one commit: a Hub that stops in between has neither, and the relay sends it again.
#[test]
fn a_delivery_and_its_relay_id_are_stored_together_or_not_at_all() {
    let hub = Hub::new();
    let db = rusqlite::Connection::open(hub.store.path()).unwrap();
    for webhook in ALL {
        let sent = hub.delivery(webhook);
        let id = format!("whbuf-{webhook}");
        db.execute_batch(
            "CREATE TRIGGER crash BEFORE INSERT ON webhook_relay_seen WHEN NEW.seen_key LIKE 'relay:%' \
             BEGIN SELECT RAISE(ABORT, 'crash'); END;",
        )
        .unwrap();
        assert_eq!(hub.store(&sent, &id), WebhookEdgeAck::Rejected(503));
        assert_eq!(hub.pending(), 0, "{webhook}");
        db.execute_batch("DROP TRIGGER crash").unwrap();
        assert_eq!(hub.store(&sent, &id), WebhookEdgeAck::Stored);
        run_everything(&hub);
        // Past every replay key of the endpoint, and the next delivery drops those.
        for hours in [25, 46] {
            hub.pass(hours * HOUR_MS);
            let ack = hub.store(&sent, &id);
            assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
        }
        assert_eq!(hub.pending(), 0);
    }
}

#[test]
fn a_signed_request_that_ran_live_does_not_run_again_as_a_kept_one() {
    for webhook in TIMED {
        let hub = Hub::new();
        let sent = hub.delivery(webhook);
        assert_eq!(hub.live(&sent), WebhookEdgeAck::Stored);
        hub.pass(48 * HOUR_MS);
        // The next delivery drops the replay keys that are over.
        assert_eq!(hub.live(&hub.event(webhook, 2)), WebhookEdgeAck::Stored);
        run_everything(&hub);
        let ack = hub.store(&sent, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
    }
}

#[test]
fn a_signed_request_that_ran_late_does_not_run_again() {
    for webhook in TIMED {
        let hub = Hub::new();
        let sent = hub.delivery(webhook);
        hub.pass(30 * HOUR_MS);
        assert_eq!(hub.store(&sent, "whbuf-1"), WebhookEdgeAck::Stored);
        run_everything(&hub);
        assert_eq!(hub.live(&sent), WebhookEdgeAck::Rejected(400));
        hub.pass(30 * HOUR_MS);
        assert_eq!(hub.live(&hub.event(webhook, 2)), WebhookEdgeAck::Stored);
        run_everything(&hub);
        // Under another id, and with another time of arrival its signature allows.
        let mut again = sent.clone();
        again.received_at_ms += 30_000;
        for delivery in [&sent, &again] {
            let ack = hub.store(delivery, "whbuf-2");
            assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
        }
        assert_eq!(hub.pending(), 0);
    }
}

/// A sender that got no answer from a live delivery signs it again, and the Hub is offline by then.
#[test]
fn a_retry_that_was_kept_is_the_event_that_ran_live() {
    for webhook in ["standard", "stripe"] {
        let hub = Hub::new();
        assert_eq!(hub.live(&hub.delivery(webhook)), WebhookEdgeAck::Stored);
        hub.pass(HOUR_MS);
        let retry = hub.delivery(webhook);
        hub.pass(71 * HOUR_MS);
        assert_eq!(hub.live(&hub.event(webhook, 2)), WebhookEdgeAck::Stored);
        let ack = hub.store(&retry, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
    }
}

/// An idempotency key is good for a day. The one after it is another event.
#[test]
fn an_id_that_comes_back_after_its_time_is_a_new_delivery() {
    let hub = Hub::new();
    let named = || {
        let mut delivery = hub.delivery("url-token");
        let headers = &mut delivery.headers;
        headers.insert("idempotency-key".into(), "daily".into());
        delivery
    };
    assert_eq!(hub.live(&named()), WebhookEdgeAck::Stored);
    hub.pass(23 * HOUR_MS);
    let same = named();
    hub.pass(2 * HOUR_MS);
    let next = named();
    hub.pass(HOUR_MS);
    assert_eq!(hub.store(&same, "whbuf-1"), WebhookEdgeAck::Duplicate);
    assert_eq!(hub.store(&next, "whbuf-2"), WebhookEdgeAck::Stored);
}

/// Far more than the replay keys an endpoint may hold, and past the limit for these rows.
#[test]
fn what_relays_delivered_never_blocks_an_endpoint_and_stays_bounded() {
    let hub = Hub::new();
    let first = hub.delivery("slack");
    assert_eq!(hub.live(&first), WebhookEdgeAck::Stored);
    let db = rusqlite::Connection::open(hub.store.path()).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50000)
         INSERT INTO webhook_relay_seen
         SELECT 'slack', 'filler:' || i, ?1, ?2, ?2 FROM n",
        rusqlite::params![START_MS as i64, (START_MS + 75 * HOUR_MS) as i64],
    )
    .unwrap();
    hub.pass(2 * HOUR_MS);
    let later = hub.delivery("slack");
    hub.pass(HOUR_MS);
    assert_eq!(hub.live(&hub.delivery("slack")), WebhookEdgeAck::Stored);
    let rows = "SELECT count(*) FROM webhook_relay_seen WHERE webhook_id = 'slack'";
    let rows: i64 = db.query_row(rows, [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 50_000);
    // The row of the first one is gone. It still does not run again, and one that arrived later does run.
    assert_eq!(hub.answer(&first, "whbuf-1"), MAY_HAVE_RUN);
    assert_eq!(hub.store(&later, "whbuf-2"), WebhookEdgeAck::Stored);
}

#[test]
fn a_webhook_that_moves_takes_along_what_relays_delivered() {
    let (from, to) = (Hub::new(), Hub::empty());
    let kept = ["slack", "url-token"].map(|webhook| from.delivery(webhook));
    let ran_live = from.delivery("standard");
    assert_eq!(from.live(&ran_live), WebhookEdgeAck::Stored);
    from.pass(30 * HOUR_MS);
    for delivery in &kept {
        assert_eq!(from.store(delivery, "whbuf-1"), WebhookEdgeAck::Stored);
    }
    run_everything(&from);
    for webhook in ["slack", "url-token", "standard"] {
        from.move_to(&to, webhook);
    }
    to.pass(60 * HOUR_MS);
    for delivery in kept.iter().chain([&ran_live]) {
        let webhook = &delivery.webhook_id;
        let ack = to.store(delivery, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
        let keys = to.store.load_live_replay_nonces_for(webhook, 0).unwrap();
        assert!(keys.iter().all(|(key, _)| !key.starts_with("relay-")));
    }
    assert_eq!(to.pending(), 0);
}

/// Rows from after everything so far and before everything that follows, in a webhook that remembers a delivery for so
/// many hours.
fn fill(hub: &Hub, webhook: &str, prefix: &str, rows: u32, hours: u64) {
    let db = rusqlite::Connection::open(hub.store.path()).unwrap();
    hub.pass(MINUTE_MS);
    let expires_ms = hub.now.load(Ordering::SeqCst) + hours * HOUR_MS;
    hub.pass(MINUTE_MS);
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
         INSERT INTO webhook_relay_seen SELECT ?2, ?3 || i, ?4, ?5, ?5 FROM n",
        rusqlite::params![
            rows,
            webhook,
            prefix,
            (START_MS + HOUR_MS) as i64,
            expires_ms as i64
        ],
    )
    .unwrap();
}

/// The id is all that tells a repeat from a new delivery here, so it is the last thing to be dropped.
#[test]
fn a_relay_id_outlives_everything_else_and_is_never_dropped_silently() {
    let hub = Hub::new();
    let sent = hub.delivery("url-token");
    hub.pass(2 * HOUR_MS);
    let later = hub.delivery("url-token");
    assert_eq!(hub.store(&sent, "whbuf-1"), WebhookEdgeAck::Stored);
    fill(&hub, "url-token", "filler:", 50_000, 74);
    assert_eq!(hub.live(&later), WebhookEdgeAck::Stored);
    assert_eq!(hub.store(&later, "whbuf-2"), WebhookEdgeAck::Stored);
    assert_eq!(hub.store(&sent, "whbuf-1"), WebhookEdgeAck::Duplicate);
    // Even with nothing but ids.
    fill(&hub, "url-token", "relay:filler", 50_000, 74);
    let latest = hub.delivery("url-token");
    assert_eq!(hub.store(&latest, "whbuf-3"), WebhookEdgeAck::Stored);
    // Neither the one that ran nor one that never did gets an answer that would end it.
    assert_eq!(hub.answer(&sent, "whbuf-1"), MAY_HAVE_RUN);
    assert_eq!(hub.answer(&sent, "whbuf-never-came"), MAY_HAVE_RUN);
    assert_eq!(hub.store(&latest, "whbuf-3"), WebhookEdgeAck::Duplicate);
    assert_eq!(hub.store(&latest, "whbuf-4"), WebhookEdgeAck::Stored);
}

/// Where the signature has no time of its own, only what is remembered stops a repeat, also days later.
#[test]
fn a_forgotten_request_without_a_signed_time_does_not_run_again() {
    for webhook in UNTIMED {
        let hub = Hub::new();
        assert_eq!(hub.live(&hub.delivery(webhook)), WebhookEdgeAck::Stored);
        fill(&hub, webhook, "sha256:filler", 50_000, 146);
        assert_eq!(hub.live(&hub.event(webhook, 2)), WebhookEdgeAck::Stored);
        run_everything(&hub);
        hub.pass(71 * HOUR_MS);
        let retry = hub.delivery(webhook);
        let other = hub.event(webhook, 3);
        // Past the replay keys of the first one.
        hub.pass(2 * HOUR_MS);
        for (delivery, id) in [(&retry, "whbuf-1"), (&other, "whbuf-2")] {
            assert_eq!(hub.answer(delivery, id), MAY_HAVE_RUN, "{webhook}");
        }
        assert_eq!(hub.pending(), 0, "{webhook}");
        // The owner sees both, and a sender that sends one again gets it through.
        let refused = hub.store.list_ingress_rejections(webhook, 10).unwrap();
        let verdicts: Vec<_> = refused.iter().map(|r| r.verdict.as_str()).collect();
        assert_eq!(verdicts, ["may_have_run", "may_have_run"], "{webhook}");
        assert_eq!(hub.live(&other), WebhookEdgeAck::Stored, "{webhook}");
    }
}

/// The id of an event is all that ties a retry with a new time to it.
#[test]
fn a_forgotten_event_id_does_not_let_the_event_run_again() {
    let hub = Hub::new();
    assert_eq!(hub.live(&hub.delivery("stripe")), WebhookEdgeAck::Stored);
    fill(&hub, "stripe", "id:filler", 50_000, 146);
    assert_eq!(hub.live(&hub.event("stripe", 2)), WebhookEdgeAck::Stored);
    run_everything(&hub);
    hub.pass(71 * HOUR_MS);
    let retry = hub.delivery("stripe");
    hub.pass(2 * HOUR_MS);
    assert_eq!(hub.answer(&retry, "whbuf-1"), MAY_HAVE_RUN);
    assert_eq!(hub.pending(), 0);
}

/// A sender may repeat an event for three days, and a relay may keep that repeat for three more.
#[test]
fn a_late_retry_that_then_waited_for_days_is_the_same_event() {
    for webhook in UNTIMED.into_iter().chain(["stripe"]) {
        let hub = Hub::new();
        assert_eq!(hub.live(&hub.delivery(webhook)), WebhookEdgeAck::Stored);
        hub.pass(71 * HOUR_MS);
        let retry = hub.delivery(webhook);
        hub.pass(70 * HOUR_MS);
        assert_eq!(hub.live(&hub.event(webhook, 2)), WebhookEdgeAck::Stored);
        let ack = hub.store(&retry, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
    }
}

/// As on the live path: with no signed time, the same body is a new delivery once the replay window is over.
#[test]
fn a_body_that_comes_again_after_its_window_is_a_new_delivery() {
    for (webhook, window_ms) in [("unsigned-time", HOUR_MS), ("body-hmac", 73 * HOUR_MS)] {
        for kept in [false, true] {
            let hub = Hub::new();
            assert_eq!(hub.direct(&hub.delivery(webhook)), Accepted);
            hub.pass(window_ms);
            let again = hub.delivery(webhook);
            if kept {
                hub.pass(HOUR_MS);
                let ack = hub.store(&again, "whbuf-1");
                assert_eq!(ack, WebhookEdgeAck::Stored, "{webhook}");
            } else {
                assert_eq!(hub.direct(&again), Accepted, "{webhook}");
            }
        }
    }
}

/// A sender may know both addresses of a webhook, the relay's and the Hub's own.
#[test]
fn a_request_the_hub_took_itself_does_not_run_again_as_a_kept_one() {
    for webhook in ALL.into_iter().filter(|webhook| *webhook != "url-token") {
        let hub = Hub::new();
        let sent = hub.delivery(webhook);
        assert_eq!(hub.direct(&sent), Accepted, "{webhook}");
        let mut kept = sent.clone();
        kept.received_at_ms += MINUTE_MS;
        // The next delivery drops the replay keys that are over.
        hub.pass(72 * HOUR_MS + MINUTE_MS);
        assert_eq!(hub.direct(&hub.event(webhook, 2)), Accepted, "{webhook}");
        run_everything(&hub);
        let ack = hub.store(&kept, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
        assert_eq!(hub.pending(), 0, "{webhook}");
    }
}

#[test]
fn a_kept_request_that_ran_does_not_run_again_at_the_hubs_own_address() {
    for webhook in ["slack", "standard", "github", "body-hmac"] {
        for by_relay in [false, true] {
            let mut hub = Hub::new();
            let sent = hub.delivery(webhook);
            hub.pass(MINUTE_MS);
            assert_eq!(hub.store(&sent, "whbuf-1"), WebhookEdgeAck::Stored);
            run_everything(&hub);
            assert_eq!(hub.direct(&sent), Replay, "{webhook}");
            // Signed again with the new secret, its time still inside the window.
            hub.now.store(START_MS, Ordering::SeqCst);
            hub.replace_secret(webhook);
            let again = hub.delivery(webhook);
            hub.pass(2 * MINUTE_MS);
            if by_relay {
                assert_eq!(hub.live(&again), WebhookEdgeAck::Duplicate, "{webhook}");
            } else {
                assert_eq!(hub.direct(&again), Replay, "{webhook}");
            }
            assert_eq!(hub.pending(), 0, "{webhook}");
        }
    }
}

/// The first event still waits at the relay when the second one, under the same name, comes straight to the Hub.
#[test]
fn a_name_that_was_used_again_does_not_end_the_event_that_waits() {
    let daily = |hub: &Hub, webhook: &str| {
        let mut delivery = hub.delivery(webhook);
        if webhook == "url-token" {
            let headers = &mut delivery.headers;
            headers.insert("idempotency-key".into(), "daily".into());
            headers.insert("x-webhook-secret".into(), TOKEN.into());
            delivery.url_secret = None;
        }
        delivery
    };
    for (webhook, hours) in [("url-token", 25), ("unsigned-time", 2)] {
        // While the second one's replay keys last, and after them.
        for later in [MINUTE_MS, 26 * HOUR_MS] {
            let hub = Hub::new();
            let first = daily(&hub, webhook);
            hub.pass(hours * HOUR_MS);
            let second = daily(&hub, webhook);
            assert_eq!(hub.direct(&second), Accepted, "{webhook}");
            hub.pass(later);
            assert_eq!(hub.answer(&first, "whbuf-1"), MAY_HAVE_RUN, "{webhook}");
            // The second one itself is known.
            assert_eq!(hub.store(&second, "whbuf-2"), WebhookEdgeAck::Duplicate);
            assert_eq!(hub.pending(), 1);
        }
    }
}

impl Hub {
    /// The Hub ran until now with a version from before this memory, which left only its replay keys. Now it is updated.
    fn update(&mut self) {
        rusqlite::Connection::open(self.store.path())
            .unwrap()
            .execute_batch(
                "DROP TABLE webhook_relay_seen; DROP TABLE webhook_relay_forgotten; \
                 DELETE FROM gateway_migration_state;",
            )
            .unwrap();
        (self.store, self.ingress) = Hub::open(&self.dir, &self.now);
    }
}

/// The older version ran the second one while the first one waited.
#[test]
fn what_ran_before_the_update_does_not_end_an_older_event_that_waits() {
    let mut hub = Hub::new();
    let first = hub.delivery("unsigned-time");
    hub.pass(2 * HOUR_MS);
    let second = hub.delivery("unsigned-time");
    assert_eq!(hub.direct(&second), Accepted);
    hub.update();
    hub.pass(HOUR_MS);
    assert_eq!(hub.answer(&first, "whbuf-1"), MAY_HAVE_RUN);
    assert_eq!(hub.store(&second, "whbuf-2"), WebhookEdgeAck::Duplicate);
    assert_eq!(hub.pending(), 1);
}

/// The replay keys are carried over once.
#[test]
fn what_ran_before_the_update_does_not_run_again() {
    for webhook in ["github", "vercel", "body-hmac", "stripe", "standard"] {
        let mut hub = Hub::new();
        assert_eq!(hub.direct(&hub.delivery(webhook)), Accepted, "{webhook}");
        run_everything(&hub);
        hub.update();
        // As late as the sender may repeat it, and then past every replay key.
        hub.pass(if webhook == "standard" { 23 } else { 71 } * HOUR_MS);
        let retry = hub.delivery(webhook);
        hub.pass(50 * HOUR_MS);
        assert_eq!(hub.direct(&hub.event(webhook, 2)), Accepted, "{webhook}");
        run_everything(&hub);
        let ack = hub.store(&retry, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
        assert_eq!(hub.pending(), 0, "{webhook}");
    }
}

/// A move takes what fits. What it leaves behind makes the new Hub careful, and it does not end what waits at a relay.
#[test]
fn a_delivery_that_never_ran_is_not_called_a_duplicate_after_a_move() {
    let (from, to) = (Hub::new(), Hub::empty());
    let waiting = from.delivery("url-token");
    from.pass(2 * HOUR_MS);
    let later = from.delivery("url-token");
    fill(&from, "url-token", "relay:filler", 9_000, 74);
    from.move_to(&to, "url-token");
    to.pass(3 * HOUR_MS);
    assert_eq!(to.answer(&waiting, "whbuf-1"), MAY_HAVE_RUN);
    assert_eq!(to.store(&later, "whbuf-2"), WebhookEdgeAck::Stored);
}

#[test]
fn a_relay_id_moves_first_when_not_everything_fits() {
    let (from, to) = (Hub::new(), Hub::empty());
    let sent = from.delivery("url-token");
    from.pass(HOUR_MS);
    assert_eq!(from.store(&sent, "whbuf-1"), WebhookEdgeAck::Stored);
    run_everything(&from);
    fill(&from, "url-token", "filler:", 9_000, 74);
    from.move_to(&to, "url-token");
    to.pass(HOUR_MS);
    assert_eq!(to.store(&sent, "whbuf-1"), WebhookEdgeAck::Duplicate);
}

/// A sender that signs the same request with its new secret has not made a new one.
#[test]
fn a_request_signed_again_after_a_new_secret_is_the_same_request() {
    for webhook in ["slack", "standard"] {
        let mut hub = Hub::new();
        assert_eq!(hub.live(&hub.delivery(webhook)), WebhookEdgeAck::Stored);
        hub.secret = WebhookSecret::new(b"another-secret-0123456789".to_vec()).unwrap();
        let again = hub.delivery(webhook);
        let next = hub.event(webhook, 2);
        let endpoint = match webhook {
            "slack" => WebhookEndpoint::slack(webhook, hub.secret.clone()),
            _ => WebhookEndpoint::standard_webhooks(webhook, hub.secret.clone()),
        };
        hub.ingress.register_endpoint(endpoint).unwrap();
        hub.pass(48 * HOUR_MS);
        let ack = hub.store(&again, "whbuf-1");
        assert_eq!(ack, WebhookEdgeAck::Duplicate, "{webhook}");
        if webhook == "standard" {
            // Same second, same body, another message.
            assert_eq!(hub.store(&next, "whbuf-2"), WebhookEdgeAck::Stored);
        }
    }
}

#[test]
fn deliveries_of_the_same_millisecond_run_in_the_order_they_came() {
    let hub = Hub::new();
    let sent: Vec<_> = (0..12).map(|n| hub.event("linear", n)).collect();
    hub.pass(HOUR_MS);
    for (n, delivery) in sent.iter().enumerate() {
        let id = format!("whbuf-{n}");
        assert_eq!(hub.store(delivery, &id), WebhookEdgeAck::Stored);
    }
    let bodies = |hub: &Hub| -> Vec<String> {
        let pending = hub.store.pending_webhooks(100).unwrap();
        let bodies = pending
            .into_iter()
            .map(|row| URL_SAFE_NO_PAD.encode(row.body));
        bodies.collect()
    };
    let expected: Vec<_> = sent.iter().map(|d| d.body_b64.clone()).collect();
    assert_eq!(bodies(&hub), expected);
}
