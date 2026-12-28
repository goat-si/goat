//! Quarantined Auto-Hub webhook import on gateway.sqlite (B-02 Stage 1).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::WebhookIngressVerdict;
use goat2_contracts::public_webhook::{SealedWebhookSecret, WebhookEdgeAck};

use super::*;
use crate::gateway::edge::edge_ack_for;
use crate::gateway::store::{GatewayStoreError, MAX_PENDING_WEBHOOK_BYTES};
use crate::gateway::webhooks::{
    GITHUB_REPLAY_RETENTION_SECS, InboundWebhookRequest, WebhookEndpoint, WebhookGatewayError,
    WebhookIngressGateway, compute_github_signature,
};

const START_MS: u64 = 1_764_624_000_000;

fn clock(now: &Arc<AtomicU64>) -> crate::gateway::share_links::ClockFn {
    let now = Arc::clone(now);
    Arc::new(move || now.load(Ordering::SeqCst))
}

fn github_request(id: &str, secret: &WebhookSecret, delivery: &str) -> InboundWebhookRequest {
    let body = format!(r#"{{"delivery":"{delivery}"}}"#).into_bytes();
    let mut headers = BTreeMap::new();
    headers.insert(
        "X-Hub-Signature-256".to_owned(),
        compute_github_signature(secret, &body),
    );
    headers.insert("X-GitHub-Delivery".to_owned(), delivery.to_owned());
    InboundWebhookRequest::new(id, headers, body)
}

fn sealed() -> SealedWebhookSecret {
    SealedWebhookSecret {
        recipient_node_id: "node-b".into(),
        ephemeral_public: "eph".into(),
        nonce: "nonce".into(),
        ciphertext: "ct".into(),
    }
}

fn import_of(snapshot: &WebhookGatewaySnapshot) -> StagedWebhookImport {
    StagedWebhookImport {
        config: snapshot.endpoint.config.clone(),
        scheme: snapshot.endpoint.scheme,
        timestamp_in_signed_payload: snapshot.endpoint.timestamp_in_signed_payload,
        sealed_secret: sealed(),
        public_route: None,
        sealed_url_secret: snapshot.endpoint.url_secret.as_ref().map(|_| sealed()),
        replay_nonces: snapshot.replay_nonces.clone(),
        outbox: snapshot.outbox.clone(),
    }
}

/// Source A accepts a GitHub delivery (pending in its outbox), snapshots, and target B stages, activates and
/// promotes it. Staged rows stay invisible to the outbox consumer and to ingress until activation; the 72h
/// GitHub replay key travels, so B answers a replay 71h later with 409 (Duplicate).
#[test]
fn staged_transfer_is_quarantined_until_activation_and_keeps_72h_replay() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let a_store = Arc::new(GatewayStore::open(dir.path().join("a/gateway.sqlite")).unwrap());
    let b_store = Arc::new(GatewayStore::open(dir.path().join("b/gateway.sqlite")).unwrap());
    let a = WebhookIngressGateway::with_store(clock(&now), a_store.clone()).unwrap();
    let secret = WebhookSecret::new(b"transfer-secret".to_vec()).unwrap();
    a.register_endpoint(WebhookEndpoint::github("wh-gh", secret.clone()))
        .unwrap();
    let req = github_request("wh-gh", &secret, "gh-dlv-1");
    assert_eq!(
        a.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // Source fence: the consumer skips the webhook and new deliveries get a retryable 503.
    a_store.fence_webhook_for_export("wh-gh", "t1").unwrap();
    a_store.fence_webhook_for_export("wh-gh", "t1").unwrap();
    assert!(a_store.pending_webhooks(64).unwrap().is_empty());
    let blocked = a.verify_delivery(&github_request("wh-gh", &secret, "gh-dlv-src-late"));
    assert_eq!(edge_ack_for(&blocked), WebhookEdgeAck::Rejected(503));
    assert_eq!(
        crate::gateway::edge::edge_error_code(&blocked),
        Some("migrating")
    );
    assert!(matches!(
        a_store.fence_webhook_for_export("wh-gh", "t-other"),
        Err(GatewayStoreError::TransferFenced)
    ));

    let snapshot = a_store
        .snapshot_webhook("wh-gh", now.load(Ordering::SeqCst))
        .unwrap()
        .expect("snapshot");
    assert_eq!(snapshot.outbox.len(), 1);
    assert!(
        snapshot
            .replay_nonces
            .iter()
            .all(|(_, exp)| *exp >= START_MS + GITHUB_REPLAY_RETENTION_SECS * 1000),
        "GitHub nonces keep their 72h expiry"
    );
    let kinds = ["sha256:", "id:", "relay-seen:"].map(|kind| {
        let keys = snapshot.replay_nonces.iter();
        keys.filter(|(key, _)| key.starts_with(kind)).count()
    });
    assert_eq!(
        kinds,
        [1, 1, 2],
        "signature and delivery-id keys, and both for what a relay may bring later"
    );
    assert_eq!(snapshot.replay_nonces.len(), 4);

    let b = WebhookIngressGateway::with_store(clock(&now), b_store.clone()).unwrap();
    b_store
        .stage_webhook_transfer("t1", &import_of(&snapshot), START_MS)
        .unwrap();
    // Quarantine: nothing live, nothing the 1 s consumer can read, ingress still 404.
    assert!(b_store.pending_webhooks(64).unwrap().is_empty());
    assert!(b_store.load_webhook_endpoint("wh-gh").unwrap().is_none());
    assert_eq!(
        b.verify_delivery(&req).unwrap_err(),
        WebhookGatewayError::UnknownEndpoint
    );
    assert_eq!(b_store.staged_webhook_transfer_ids().unwrap(), vec!["t1"]);
    let staged = b_store.staged_webhook_transfer("t1").unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].outbox.len(), 1);
    assert_eq!(staged[0].replay_nonces, snapshot.replay_nonces);
    assert_eq!(staged[0].sealed_secret, sealed());

    // Step 1: endpoint + nonces together. The staged outbox row is still invisible.
    b_store
        .activate_staged_webhook("t1", "wh-gh", &secret, None, None)
        .unwrap();
    b_store
        .activate_staged_webhook("t1", "wh-gh", &secret, None, None)
        .expect("activation is idempotent");
    assert!(b_store.pending_webhooks(64).unwrap().is_empty());
    // Fenced until promotion: a fresh delivery is a retryable 503, never stored.
    let early = b.verify_delivery(&github_request("wh-gh", &secret, "gh-dlv-early"));
    assert_eq!(edge_ack_for(&early), WebhookEdgeAck::Rejected(503));
    assert_eq!(
        b_store.webhook_transfer_fence("wh-gh").unwrap(),
        Some(("t1".to_owned(), "target".to_owned()))
    );

    // 71h later the transferred replay key still refuses the same GitHub delivery on B (lazy endpoint load).
    now.fetch_add(
        (GITHUB_REPLAY_RETENTION_SECS - 3_600) * 1000,
        Ordering::SeqCst,
    );
    let replay = b.verify_delivery(&req);
    assert_eq!(edge_ack_for(&replay), WebhookEdgeAck::Duplicate);
    assert_eq!(WebhookEdgeAck::Duplicate.http_status(), 409);

    // Step 3: one transaction moves the outbox and clears quarantine.
    assert_eq!(b_store.promote_webhook_outbox_staging("t1").unwrap(), 1);
    let pending = b_store.pending_webhooks(64).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].delivery_id, snapshot.outbox[0].delivery_id);
    assert_eq!(pending[0].body, snapshot.outbox[0].body);
    assert!(b_store.staged_webhook_transfer_ids().unwrap().is_empty());
    assert_eq!(b_store.webhook_transfer_fence("wh-gh").unwrap(), None);
    assert_eq!(b_store.promote_webhook_outbox_staging("t1").unwrap(), 0);

    // A fresh delivery is accepted on B with the transferred secret.
    let fresh = github_request("wh-gh", &secret, "gh-dlv-2");
    assert_eq!(
        edge_ack_for(&b.verify_delivery(&fresh)),
        WebhookEdgeAck::Stored
    );

    // The source retires its copy under its own fence only: endpoint, nonces and outbox rows go.
    assert!(a_store.retire_exported_webhook("wh-gh", "t-other").is_err());
    a_store.retire_exported_webhook("wh-gh", "t1").unwrap();
    // A tombstone stays, so nothing registers the webhook on the source again.
    assert_eq!(
        a_store.webhook_transfer_fence("wh-gh").unwrap(),
        Some(("t1".to_owned(), "retired".to_owned()))
    );
    assert!(a_store.load_webhook_endpoint("wh-gh").unwrap().is_none());
    assert!(a_store.pending_webhooks(64).unwrap().is_empty());
    assert!(
        a_store
            .load_live_replay_nonces_for("wh-gh", now.load(Ordering::SeqCst))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn discard_rolls_back_every_staged_row_and_leaves_live_tables() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let a_store = Arc::new(GatewayStore::open(dir.path().join("a.sqlite")).unwrap());
    let b_store = Arc::new(GatewayStore::open(dir.path().join("b.sqlite")).unwrap());
    let a = WebhookIngressGateway::with_store(clock(&now), a_store.clone()).unwrap();
    let secret = WebhookSecret::new(b"s".to_vec()).unwrap();
    a.register_endpoint(WebhookEndpoint::github("wh-1", secret.clone()))
        .unwrap();
    a.verify_delivery(&github_request("wh-1", &secret, "d-1"))
        .unwrap();
    let snapshot = a_store.snapshot_webhook("wh-1", START_MS).unwrap().unwrap();
    b_store
        .stage_webhook_transfer("t-rollback", &import_of(&snapshot), START_MS)
        .unwrap();
    b_store
        .discard_staged_webhook_transfer("t-rollback")
        .unwrap();
    assert!(b_store.staged_webhook_transfer_ids().unwrap().is_empty());
    assert!(
        b_store
            .staged_webhook_transfer("t-rollback")
            .unwrap()
            .is_empty()
    );
    assert!(b_store.pending_webhooks(64).unwrap().is_empty());
    assert!(b_store.load_webhook_endpoint("wh-1").unwrap().is_none());
    // The source is untouched by a target rollback.
    assert_eq!(a_store.pending_webhooks(64).unwrap().len(), 1);
}

#[test]
fn staging_refuses_a_webhook_already_live_on_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(GatewayStore::open(dir.path().join("g.sqlite")).unwrap());
    let now = Arc::new(AtomicU64::new(START_MS));
    let gw = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let secret = WebhookSecret::new(b"s".to_vec()).unwrap();
    gw.register_endpoint(WebhookEndpoint::github("wh-live", secret))
        .unwrap();
    let snapshot = store
        .snapshot_webhook("wh-live", START_MS)
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.stage_webhook_transfer("t", &import_of(&snapshot), START_MS),
        Err(GatewayStoreError::CorruptData(_))
    ));
    assert!(store.staged_webhook_transfer_ids().unwrap().is_empty());
}

#[test]
fn full_outbox_is_its_own_retryable_error() {
    let dir = tempfile::tempdir().unwrap();
    let store = GatewayStore::open(dir.path().join("g.sqlite")).unwrap();
    let big = PendingWebhook {
        delivery_id: "d-big".into(),
        webhook_id: "wh".into(),
        body: vec![0u8; MAX_PENDING_WEBHOOK_BYTES as usize + 1],
        headers: BTreeMap::new(),
        path: String::new(),
        query: String::new(),
        received_at_ms: START_MS,
    };
    let err = store
        .enqueue_webhook(&big, &[], START_MS + 1, START_MS)
        .unwrap_err();
    assert_eq!(err, GatewayStoreError::OutboxFull);
    assert_eq!(err.kind(), "outbox_full");
    let result = Err(WebhookGatewayError::Storage(err.kind()));
    assert_eq!(edge_ack_for(&result), WebhookEdgeAck::Rejected(503));
    assert_eq!(
        crate::gateway::edge::edge_error_code(&result),
        Some("outbox_full")
    );
}

/// A second gateway over the same store (the isolated listener) serves an endpoint the first registered, and
/// stops serving it once the first removes it.
#[test]
fn second_gateway_follows_the_shared_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(GatewayStore::open(dir.path().join("g.sqlite")).unwrap());
    let now = Arc::new(AtomicU64::new(START_MS));
    let main = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let isolated = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let secret = WebhookSecret::new(b"shared".to_vec()).unwrap();
    main.register_endpoint(WebhookEndpoint::github("wh-s", secret.clone()))
        .unwrap();
    let first = github_request("wh-s", &secret, "s-1");
    assert_eq!(
        isolated.verify_delivery(&first).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    // The durable replay claim is shared: the main gateway refuses the same delivery.
    assert_eq!(
        main.verify_delivery(&first).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
    main.set_held("wh-s", true).unwrap();
    assert!(isolated.sync_endpoint_from_store("wh-s").unwrap());
    assert_eq!(
        isolated
            .verify_delivery(&github_request("wh-s", &secret, "s-2"))
            .unwrap()
            .verdict,
        WebhookIngressVerdict::RejectedHold
    );
    main.remove_endpoint("wh-s").unwrap();
    assert!(!isolated.sync_endpoint_from_store("wh-s").unwrap());
    assert_eq!(
        isolated
            .verify_delivery(&github_request("wh-s", &secret, "s-3"))
            .unwrap_err(),
        WebhookGatewayError::UnknownEndpoint
    );
}

/// An activated but unpromoted import rolls back under its own fence; a webhook live outside the transfer is never
/// deleted by a rollback, and an export abort makes the source's rows visible again.
#[test]
fn rollback_and_abort_only_touch_their_own_generation() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let a_store = Arc::new(GatewayStore::open(dir.path().join("a.sqlite")).unwrap());
    let b_store = Arc::new(GatewayStore::open(dir.path().join("b.sqlite")).unwrap());
    let a = WebhookIngressGateway::with_store(clock(&now), a_store.clone()).unwrap();
    let secret = WebhookSecret::new(b"gen".to_vec()).unwrap();
    a.register_endpoint(WebhookEndpoint::github("wh-g", secret.clone()))
        .unwrap();
    a.verify_delivery(&github_request("wh-g", &secret, "g-1"))
        .unwrap();
    a_store.fence_webhook_for_export("wh-g", "t-g").unwrap();
    let snapshot = a_store.snapshot_webhook("wh-g", START_MS).unwrap().unwrap();

    // Abort on the source: fence dropped, the pending row is the consumer's again.
    assert!(a_store.release_webhook_export_fence("wh-g", "t-g").unwrap());
    assert_eq!(a_store.pending_webhooks(64).unwrap().len(), 1);
    assert!(a_store.retire_exported_webhook("wh-g", "t-g").is_err());

    b_store
        .stage_webhook_transfer("t-g", &import_of(&snapshot), START_MS)
        .unwrap();
    b_store
        .activate_staged_webhook("t-g", "wh-g", &secret, None, None)
        .unwrap();
    // Another transfer cannot activate or roll back over this generation.
    assert!(
        b_store
            .discard_activated_webhook_import("t-x", "wh-g")
            .is_err()
    );
    assert!(b_store.load_webhook_endpoint("wh-g").unwrap().is_some());
    b_store
        .discard_activated_webhook_import("t-g", "wh-g")
        .unwrap();
    assert!(b_store.load_webhook_endpoint("wh-g").unwrap().is_none());
    assert_eq!(b_store.webhook_transfer_fence("wh-g").unwrap(), None);
    assert!(b_store.staged_webhook_transfer_ids().unwrap().is_empty());

    // A webhook registered here normally is never removed by a transfer rollback.
    let b = WebhookIngressGateway::with_store(clock(&now), b_store.clone()).unwrap();
    b.register_endpoint(WebhookEndpoint::github("wh-g", secret.clone()))
        .unwrap();
    assert!(
        b_store
            .discard_activated_webhook_import("t-g", "wh-g")
            .is_err()
    );
    assert!(b_store.load_webhook_endpoint("wh-g").unwrap().is_some());
}

#[test]
fn staging_refuses_a_config_the_gateway_would_not_load() {
    let dir = tempfile::tempdir().unwrap();
    let store = GatewayStore::open(dir.path().join("g.sqlite")).unwrap();
    let mut import = StagedWebhookImport {
        config: WebhookEndpoint::github("wh-bad", WebhookSecret::new(b"s".to_vec()).unwrap())
            .config,
        scheme: crate::gateway::webhooks::WebhookAuthScheme::GitHub,
        timestamp_in_signed_payload: false,
        sealed_secret: sealed(),
        public_route: None,
        sealed_url_secret: None,
        replay_nonces: Vec::new(),
        outbox: Vec::new(),
    };
    import.config.replay_window_secs = 0;
    assert!(
        store
            .stage_webhook_transfer("t", &import, START_MS)
            .is_err()
    );
    assert!(store.staged_webhook_transfer_ids().unwrap().is_empty());
}

/// A batch the consumer read before the fence can not start an unstarted row afterwards; a started row keeps its
/// retries; the drain count sees it until it completes.
#[test]
fn claims_serialize_with_the_export_fence() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let store = Arc::new(GatewayStore::open(dir.path().join("g.sqlite")).unwrap());
    let gw = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let secret = WebhookSecret::new(b"claim".to_vec()).unwrap();
    gw.register_endpoint(WebhookEndpoint::github("wh-c", secret.clone()))
        .unwrap();
    for id in ["c-1", "c-2"] {
        gw.verify_delivery(&github_request("wh-c", &secret, id))
            .unwrap();
    }
    let batch = store.pending_webhooks(64).unwrap();
    assert_eq!(batch.len(), 2);
    assert!(store.claim_webhook(&batch[0].delivery_id).unwrap());
    store.fence_webhook_for_export("wh-c", "t-c").unwrap();
    assert!(!store.claim_webhook(&batch[1].delivery_id).unwrap());
    assert!(store.claim_webhook(&batch[0].delivery_id).unwrap());
    assert_eq!(store.claimed_webhook_rows("wh-c").unwrap(), 1);
    let visible = store.pending_webhooks(64).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].delivery_id, batch[0].delivery_id);
    store.complete_webhook(&batch[0].delivery_id).unwrap();
    assert_eq!(store.claimed_webhook_rows("wh-c").unwrap(), 0);
    assert!(!store.claim_webhook("no-such-delivery").unwrap());
}

/// Under a transfer fence the endpoint generation is frozen: no re-registration, hold change or delete.
/// Retirement is idempotent and leaves a tombstone: the id is not registered here again (only a later import of
/// the webhook takes it back), and a cached gateway drops the endpoint.
#[test]
fn fenced_endpoint_can_not_be_replaced_and_retirement_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let store = Arc::new(GatewayStore::open(dir.path().join("g.sqlite")).unwrap());
    let gw = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let secret = WebhookSecret::new(b"gen-1".to_vec()).unwrap();
    gw.register_endpoint(WebhookEndpoint::github("wh-f", secret.clone()))
        .unwrap();
    store.fence_webhook_for_export("wh-f", "t-f").unwrap();
    let replacement =
        WebhookEndpoint::github("wh-f", WebhookSecret::new(b"gen-2".to_vec()).unwrap());
    assert_eq!(
        store.upsert_webhook_endpoint(&replacement),
        Err(GatewayStoreError::TransferFenced)
    );
    assert!(gw.register_endpoint(replacement).is_err());
    assert_eq!(
        store.update_webhook_held("wh-f", true),
        Err(GatewayStoreError::TransferFenced)
    );
    assert_eq!(
        store.delete_webhook_endpoint("wh-f"),
        Err(GatewayStoreError::TransferFenced)
    );
    assert_eq!(
        store
            .load_webhook_endpoint("wh-f")
            .unwrap()
            .unwrap()
            .secret
            .as_bytes(),
        b"gen-1"
    );
    store.retire_exported_webhook("wh-f", "t-f").unwrap();
    store.retire_exported_webhook("wh-f", "t-f").unwrap();
    assert!(gw.get_scheme("wh-f").is_none());
    assert_eq!(
        gw.register_endpoint(WebhookEndpoint::github("wh-f", secret)),
        Err(WebhookGatewayError::Storage("webhook_migrating"))
    );
    assert!(store.load_webhook_endpoint("wh-f").unwrap().is_none());
    assert!(store.retire_exported_webhook("wh-f", "t-other").is_err());
    store.fence_webhook_for_import("wh-f", "t-back").unwrap();
    assert_eq!(
        store.webhook_transfer_fence("wh-f").unwrap(),
        Some(("t-back".to_owned(), "target".to_owned()))
    );
}

/// #6402 probe 4: rows already in the outbox when the claim column is added came from a consumer without claims
/// and may have been admitted: they migrate as started, so a fence keeps them draining here.
#[test]
fn legacy_outbox_rows_migrate_as_started() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("g.sqlite");
    let now = Arc::new(AtomicU64::new(START_MS));
    let secret = WebhookSecret::new(b"legacy".to_vec()).unwrap();
    {
        let store = Arc::new(GatewayStore::open(&path).unwrap());
        let gw = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
        gw.register_endpoint(WebhookEndpoint::github("wh-l", secret.clone()))
            .unwrap();
        gw.verify_delivery(&github_request("wh-l", &secret, "l-1"))
            .unwrap();
    }
    // Downgrade the file to the pre-claim schema, as an older host left it.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("ALTER TABLE webhook_outbox DROP COLUMN claimed")
            .unwrap();
    }
    let store = GatewayStore::open(&path).unwrap();
    assert_eq!(store.claimed_webhook_rows("wh-l").unwrap(), 1);
    store.fence_webhook_for_export("wh-l", "t-l").unwrap();
    let pending = store.pending_webhooks(64).unwrap();
    assert_eq!(
        pending.len(),
        1,
        "a migrated row keeps draining under the fence"
    );
    assert!(store.claim_webhook(&pending[0].delivery_id).unwrap());
}

/// The newer auth schemes (stored as `standard` plus an auth mode) survive snapshot, staging, activation and reload.
#[test]
fn transfer_keeps_every_auth_scheme() {
    use crate::gateway::webhooks::WebhookAuthScheme;
    for scheme in [
        WebhookAuthScheme::BodyHmac,
        WebhookAuthScheme::StandardWebhooks,
        WebhookAuthScheme::BearerOrPathSecret,
        WebhookAuthScheme::GitHub,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicU64::new(START_MS));
        let a_store = Arc::new(GatewayStore::open(dir.path().join("a.sqlite")).unwrap());
        let b_store = Arc::new(GatewayStore::open(dir.path().join("b.sqlite")).unwrap());
        let a = WebhookIngressGateway::with_store(clock(&now), a_store.clone()).unwrap();
        let secret = WebhookSecret::new(b"scheme-secret".to_vec()).unwrap();
        let mut endpoint = WebhookEndpoint::github("wh-s", secret.clone()).with_scheme(scheme);
        if scheme == WebhookAuthScheme::StandardWebhooks {
            // Standard Webhooks signs base64 without a prefix.
            endpoint.config.encoding = goat2_contracts::WebhookSignatureEncoding::Base64;
            endpoint.config.signature_prefix = None;
        }
        a.register_endpoint(endpoint).unwrap();
        assert_eq!(
            a_store
                .load_webhook_endpoint("wh-s")
                .unwrap()
                .unwrap()
                .scheme,
            scheme
        );
        a_store.fence_webhook_for_export("wh-s", "t-s").unwrap();
        let snapshot = a_store.snapshot_webhook("wh-s", START_MS).unwrap().unwrap();
        assert_eq!(snapshot.endpoint.scheme, scheme);
        b_store
            .stage_webhook_transfer("t-s", &import_of(&snapshot), START_MS)
            .unwrap();
        assert_eq!(
            b_store.staged_webhook_transfer("t-s").unwrap()[0].scheme,
            scheme
        );
        b_store
            .activate_staged_webhook("t-s", "wh-s", &secret, None, None)
            .unwrap();
        b_store.promote_webhook_outbox_staging("t-s").unwrap();
        assert_eq!(
            b_store
                .load_webhook_endpoint("wh-s")
                .unwrap()
                .unwrap()
                .scheme,
            scheme,
            "{scheme:?}"
        );
        assert_eq!(
            b_store
                .load_webhook_endpoints()
                .unwrap()
                .into_iter()
                .find(|e| e.config.webhook_id == "wh-s")
                .unwrap()
                .scheme,
            scheme
        );
    }
}

/// A routine save without a new secret keeps the registered one, also for an endpoint this gateway never cached
/// (activated by an Auto-Hub transfer or registered by another gateway over the store): the stored secret is used.
#[test]
fn a_secret_less_sync_uses_the_stored_secret_of_an_uncached_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let store = Arc::new(GatewayStore::open(dir.path().join("g.sqlite")).unwrap());
    let writer = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let cached_before = WebhookIngressGateway::with_store(clock(&now), store.clone()).unwrap();
    let secret = WebhookSecret::new(b"stored-only".to_vec()).unwrap();
    let endpoint = WebhookEndpoint::github("wh-s", secret.clone());
    writer.register_endpoint(endpoint.clone()).unwrap();
    let mut config = endpoint.config.clone();
    config.held = true;
    cached_before
        .sync_endpoint(
            crate::gateway::webhooks::WebhookEndpointSpec {
                config,
                scheme: endpoint.scheme,
                timestamp_in_signed_payload: endpoint.timestamp_in_signed_payload,
            },
            None,
        )
        .unwrap();
    let stored = store.load_webhook_endpoint("wh-s").unwrap().unwrap();
    assert!(stored.config.held);
    assert_eq!(stored.secret.as_bytes(), b"stored-only");
}

#[test]
fn a_declared_url_secret_moves_with_the_webhook() {
    use crate::gateway::webhooks::WebhookUrlSecret;
    let secret_files = |dir: &std::path::Path| {
        std::fs::read_dir(dir.join("gateway.sqlite-secrets"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("webhook-")
            })
            .count()
    };
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(START_MS));
    let (a_dir, b_dir) = (dir.path().join("a"), dir.path().join("b"));
    let a_store = Arc::new(GatewayStore::open(a_dir.join("gateway.sqlite")).unwrap());
    let b_store = GatewayStore::open(b_dir.join("gateway.sqlite")).unwrap();
    let a = WebhookIngressGateway::with_store(clock(&now), a_store.clone()).unwrap();
    let secret = WebhookSecret::new(b"transfer-secret".to_vec()).unwrap();
    let url_secret = WebhookUrlSecret::new("transfer-url-secret-01").unwrap();
    a.register_endpoint(
        WebhookEndpoint::github("wh-u", secret.clone()).with_url_secret(Some(url_secret.clone())),
    )
    .unwrap();
    let snapshot = a_store.snapshot_webhook("wh-u", START_MS).unwrap().unwrap();
    let mut import = import_of(&snapshot);
    // A copy that lost the sealed value can not be staged, so the target never goes live without the check.
    let sealed_url_secret = import.sealed_url_secret.take();
    assert!(sealed_url_secret.is_some());
    assert!(
        b_store
            .stage_webhook_transfer("t-u", &import, START_MS)
            .is_err()
    );
    import.sealed_url_secret = sealed_url_secret;
    b_store
        .stage_webhook_transfer("t-u", &import, START_MS)
        .unwrap();
    assert!(
        b_store.staged_webhook_transfer("t-u").unwrap()[0]
            .sealed_url_secret
            .is_some()
    );
    assert!(
        b_store
            .activate_staged_webhook("t-u", "wh-u", &secret, None, None)
            .is_err()
    );
    for _ in 0..2 {
        b_store
            .activate_staged_webhook("t-u", "wh-u", &secret, Some(&url_secret), None)
            .unwrap();
    }
    assert_eq!(
        secret_files(&b_dir),
        2,
        "a repeated activation leaves no spare files"
    );
    b_store.promote_webhook_outbox_staging("t-u").unwrap();
    let live = b_store.load_webhook_endpoint("wh-u").unwrap().unwrap();
    assert!(live.config.url_secret_required);
    assert_eq!(live.url_secret.unwrap().expose(), "transfer-url-secret-01");
    a_store.fence_webhook_for_export("wh-u", "t-u").unwrap();
    a_store.retire_exported_webhook("wh-u", "t-u").unwrap();
    assert_eq!(secret_files(&a_dir), 0);
}
