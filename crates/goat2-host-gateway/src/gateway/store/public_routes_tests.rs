use std::sync::Arc;

use goat2_contracts::public_webhook::{
    PUBLIC_WEBHOOK_TOKEN_PREFIX, PublicWebhookDelivery, SealedWebhookSecret, WebhookEdgeAck,
};
use serde_json::json;

use super::*;
use crate::gateway::edge::handle_relay_delivery;
use crate::gateway::transfer::{SealedPublicRoute, StagedWebhookImport};
use crate::gateway::webhooks::{WebhookEndpoint, WebhookIngressGateway, WebhookSecret};

const HOST: &str = "hooks.example.com";

struct Fixture {
    dir: tempfile::TempDir,
    store: Arc<GatewayStore>,
    gateway: WebhookIngressGateway,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway =
        WebhookIngressGateway::with_store(Arc::new(|| 1_000_000), Arc::clone(&store)).unwrap();
    gateway.register_endpoint(endpoint()).unwrap();
    Fixture {
        dir,
        store,
        gateway,
    }
}

/// An endpoint whose senders prove themselves with a bearer or path token.
fn endpoint() -> WebhookEndpoint {
    WebhookEndpoint::bearer_or_path_secret("hook", secret())
}

fn secret() -> WebhookSecret {
    WebhookSecret::new(b"0123456789abcdef-routine-token".to_vec()).unwrap()
}

fn offer(store: &GatewayStore, max: u32) {
    store.relay_offers().set([(HOST.to_owned(), max)].into());
}

fn delivery(epoch: u64) -> PublicWebhookDelivery {
    PublicWebhookDelivery {
        webhook_id: "hook".into(),
        hub_epoch: epoch,
        url_secret: Some("0123456789abcdef-routine-token".into()),
        headers: Default::default(),
        path: "/v1/hooks/hook".into(),
        query: String::new(),
        body_b64: "e30".into(),
        peer_ip: "198.51.100.7".into(),
        received_at_ms: 1_000_000,
    }
}

fn ask(f: &Fixture, body: serde_json::Value) -> Result<Option<serde_json::Value>, String> {
    f.gateway
        .administer(body.to_string().as_bytes())
        .map_err(|e| e.to_string())
}

#[test]
fn a_route_needs_a_relay_and_an_endpoint_and_keeps_its_token_out_of_sqlite() {
    let f = fixture();
    let body = json!({"publicRoute": {"webhookId": "hook", "enabled": true}});
    assert!(ask(&f, body.clone()).is_err(), "no relay is connected");
    offer(&f.store, 1000);
    assert!(f.store.open_public_route("other", false, false).is_err());
    let changed = f.store.relay_offers().routes_changed();
    let answer = ask(&f, body.clone()).unwrap().unwrap();
    assert!(changed.has_changed().unwrap());
    let route = f.store.public_route("hook").unwrap().unwrap();
    assert_eq!(answer["publicUrl"], route.address());
    assert!(
        route
            .address()
            .starts_with("https://hooks.example.com/v1/hooks/whpub_")
    );
    assert_eq!((route.hub_epoch, route.max_body_bytes), (1, 1000));
    // Asking again, and a routine save, both keep the address.
    assert_eq!(ask(&f, body).unwrap().unwrap(), answer);
    f.gateway.register_endpoint(endpoint()).unwrap();
    assert_eq!(f.store.public_route("hook").unwrap().unwrap(), route);
    // Other options are another record: a new token at the next epoch.
    let next = f.store.open_public_route("hook", true, false).unwrap();
    assert_eq!(next.hub_epoch, 2);
    assert_ne!(next.token, route.token);

    drop(f.gateway);
    for entry in std::fs::read_dir(f.dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let found = bytes
                .windows(PUBLIC_WEBHOOK_TOKEN_PREFIX.len())
                .any(|w| w == PUBLIC_WEBHOOK_TOKEN_PREFIX.as_bytes());
            assert!(!found, "a route token in {}", path.display());
        }
    }
    assert!(!format!("{next:?}").contains("whpub_"));
}

#[test]
fn a_deleted_webhook_is_revoked_before_it_is_forgotten() {
    let f = fixture();
    offer(&f.store, 1000);
    let route = f.store.open_public_route("hook", false, false).unwrap();
    let tasks = || f.store.public_route_tasks(HOST).unwrap();
    assert_eq!(tasks(), [PublicRouteTask::Register(route.clone())]);
    assert!(
        f.store
            .public_route_tasks("other.example.com")
            .unwrap()
            .is_empty()
    );
    f.gateway.remove_endpoint("hook").unwrap();
    assert_eq!(f.store.public_route("hook").unwrap(), None);
    assert_eq!(tasks(), [PublicRouteTask::Revoke(route.clone())]);
    // Opened again before the relay heard of it: the late confirmation forgets nothing.
    f.gateway.register_endpoint(endpoint()).unwrap();
    let again = f.store.open_public_route("hook", false, false).unwrap();
    assert_eq!(again.hub_epoch, 2);
    f.store.forget_removed_route(&route).unwrap();
    assert_eq!(tasks(), [PublicRouteTask::Register(again.clone())]);
    assert!(f.store.close_public_route("hook").unwrap());
    f.store.forget_removed_route(&again).unwrap();
    assert!(tasks().is_empty());
}

#[test]
fn a_relay_delivery_is_stored_only_for_the_route_and_epoch_held_here() {
    let f = fixture();
    let handle = |epoch| handle_relay_delivery(&f.gateway, &f.store, &delivery(epoch));
    assert_eq!(handle(1).0, WebhookEdgeAck::Rejected(404), "no route");
    offer(&f.store, 1000);
    f.store.open_public_route("hook", true, false).unwrap();
    assert_eq!(
        handle(2),
        (WebhookEdgeAck::HubOffline, Some("hub_epoch_mismatch"))
    );
    assert!(f.store.pending_webhooks(10).unwrap().is_empty());
    assert_eq!(handle(1), (WebhookEdgeAck::Stored, None));
    let rows = f.store.pending_webhooks(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "/v1/hooks/hook");
    // Moving away: nothing is registered, and a delivery is told to come back.
    f.store.fence_webhook_for_export("hook", "t1").unwrap();
    assert!(f.store.public_route_tasks(HOST).unwrap().is_empty());
    assert!(f.store.close_public_route("hook").is_err());
    let mut next = delivery(1);
    next.body_b64 = "e30K".into();
    assert_eq!(
        handle_relay_delivery(&f.gateway, &f.store, &next),
        (WebhookEdgeAck::Rejected(503), Some("migrating"))
    );
    f.store.retire_exported_webhook("hook", "t1").unwrap();
    assert!(
        f.store.public_route_tasks(HOST).unwrap().is_empty(),
        "never revoked"
    );
    assert_eq!(handle(1).0, WebhookEdgeAck::Rejected(404));
}

#[test]
fn a_transfer_brings_the_route_and_a_rollback_drops_it_without_revoking() {
    let source = fixture();
    offer(&source.store, 1000);
    let route = source.store.open_public_route("hook", true, false).unwrap();
    let snapshot = source.store.snapshot_webhook("hook", 1).unwrap().unwrap();
    assert_eq!(snapshot.public_route, Some(route.clone()));

    let sealed = SealedWebhookSecret {
        recipient_node_id: "node-b".into(),
        ephemeral_public: "AA".into(),
        nonce: "AA".into(),
        ciphertext: "AA".into(),
    };
    let dir = tempfile::tempdir().unwrap();
    let store = GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap();
    let import = StagedWebhookImport {
        config: snapshot.endpoint.config.clone(),
        scheme: snapshot.endpoint.scheme,
        timestamp_in_signed_payload: false,
        sealed_secret: sealed.clone(),
        sealed_url_secret: None,
        public_route: Some(SealedPublicRoute {
            host: route.host.clone(),
            max_body_bytes: route.max_body_bytes,
            forward_bearer: false,
            sealed_token: sealed,
        }),
        replay_nonces: Vec::new(),
        outbox: Vec::new(),
    };
    store.stage_webhook_transfer("t1", &import, 1).unwrap();
    let moved = PublicWebhookRoute {
        hub_epoch: 2,
        ..route
    };
    let activate = |route| store.activate_staged_webhook("t1", "hook", &secret(), None, route);
    assert!(activate(None).is_err(), "the staged route must be opened");
    activate(Some(&moved)).unwrap();
    activate(Some(&moved)).unwrap();
    assert_eq!(store.public_route("hook").unwrap(), Some(moved.clone()));
    assert!(
        store.public_route_tasks(HOST).unwrap().is_empty(),
        "still moving"
    );
    store
        .discard_activated_webhook_import("t1", "hook")
        .unwrap();
    assert_eq!(store.public_route("hook").unwrap(), None);
    assert!(store.public_route_tasks(HOST).unwrap().is_empty());

    store.stage_webhook_transfer("t1", &import, 1).unwrap();
    activate(Some(&moved)).unwrap();
    store.promote_webhook_outbox_staging("t1").unwrap();
    assert_eq!(
        store.public_route_tasks(HOST).unwrap(),
        [PublicRouteTask::Register(moved)]
    );
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "gateway.sqlite",
        |dir| {
            GatewayStore::open(dir.join("gateway.sqlite")).unwrap();
        },
    );
}

/// The new address may be on another relay. The first one still has to hear that the old one stopped.
#[test]
fn a_relay_that_loses_an_address_to_another_is_told_too() {
    let f = fixture();
    let offers = |hosts: &[&str]| {
        let hosts = hosts.iter().map(|host| ((*host).to_owned(), 1000));
        f.store.relay_offers().set(hosts.collect());
    };
    offers(&["b.example.com"]);
    let first = f.store.open_public_route("hook", true, false).unwrap();
    // Both are there: the webhook stays where it is.
    offers(&["a.example.com", "b.example.com"]);
    f.store.close_public_route("hook").unwrap();
    let second = f.store.open_public_route("hook", true, false).unwrap();
    assert_eq!(second.host, "b.example.com");
    assert!(!f.store.public_route_removal_pending("hook").unwrap());

    offers(&["a.example.com"]);
    f.store.close_public_route("hook").unwrap();
    let third = f.store.open_public_route("hook", true, false).unwrap();
    assert_eq!(third.host, "a.example.com");
    assert!(third.hub_epoch > second.hub_epoch && second.hub_epoch > first.hub_epoch);
    assert!(f.store.public_route_removal_pending("hook").unwrap());
    let tasks = f.store.public_route_tasks("b.example.com").unwrap();
    let [PublicRouteTask::Revoke(old)] = &tasks[..] else {
        panic!("{tasks:?}");
    };
    assert_eq!(
        (&old.webhook_id[..], old.hub_epoch),
        ("hook", second.hub_epoch)
    );
    f.store.forget_removed_route(old).unwrap();
    assert!(!f.store.public_route_removal_pending("hook").unwrap());
    assert!(
        f.store
            .public_route_tasks("b.example.com")
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.store.public_route("hook").unwrap().unwrap(), third);

    // Back on the first relay the new record there replaces the old one by itself.
    offers(&["b.example.com"]);
    f.store.close_public_route("hook").unwrap();
    f.store.open_public_route("hook", true, false).unwrap();
    offers(&["a.example.com"]);
    f.store.close_public_route("hook").unwrap();
    f.store.open_public_route("hook", true, false).unwrap();
    let tasks = f.store.public_route_tasks("a.example.com").unwrap();
    assert!(matches!(&tasks[..], [PublicRouteTask::Register(_)]));
}
