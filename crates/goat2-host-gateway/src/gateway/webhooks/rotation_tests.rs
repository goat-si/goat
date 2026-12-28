//! A rotation keeps both secrets valid for its grace, for every way an endpoint is authenticated.

use super::hardening_tests::{NOW_MS, gateway, github, slack, store};
use super::*;
use WebhookIngressVerdict as Verdict;

const HOUR_MS: u64 = 3_600_000;

fn secret(text: &str) -> WebhookSecret {
    WebhookSecret::new(text.as_bytes().to_vec()).unwrap()
}

fn secret_files(dir: &tempfile::TempDir) -> usize {
    let files = std::fs::read_dir(dir.path().join("gateway.sqlite-secrets")).unwrap();
    files
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("webhook-")
        })
        .count()
}

/// A clock the test moves, over one store.
fn clocked(store: &Arc<GatewayStore>) -> (Arc<AtomicU64>, WebhookIngressGateway) {
    let now = Arc::new(AtomicU64::new(NOW_MS));
    let read = Arc::clone(&now);
    let clock: ClockFn = Arc::new(move || read.load(Ordering::SeqCst));
    let gateway = WebhookIngressGateway::with_store(clock, Arc::clone(store)).unwrap();
    (now, gateway)
}

fn signed(key: &str, delivery: &str) -> InboundWebhookRequest {
    let mut request = github("wh", delivery, delivery.as_bytes());
    let signature = compute_github_signature(&secret(key), &request.body);
    request
        .headers
        .insert("x-hub-signature-256".to_owned(), signature);
    request
}

#[test]
fn both_secrets_work_until_the_grace_ends_and_the_receipt_names_the_one_that_matched() {
    let (dir, store) = store();
    let (now, gateway) = clocked(&store);
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret("old-secret")))
        .unwrap();
    let until = NOW_MS + HOUR_MS;
    assert!(
        store
            .rotate_with_grace("wh", &secret("new-secret"), until, NOW_MS)
            .unwrap()
    );
    // The same request again changes nothing, and in particular does not end the grace.
    assert!(
        !store
            .rotate_with_grace("wh", &secret("new-secret"), until, NOW_MS)
            .unwrap()
    );
    assert_eq!(secret_files(&dir), 2);

    let new = gateway.receive(&signed("new-secret", "a")).unwrap();
    assert_eq!(new.decision.verdict, Verdict::Accepted);
    assert_eq!(new.matched_secret, Some(MatchedSecret::Current));
    now.store(until, Ordering::SeqCst);
    let old = gateway.receive(&signed("old-secret", "b")).unwrap();
    assert_eq!(old.decision.verdict, Verdict::Accepted);
    assert_eq!(old.matched_secret, Some(MatchedSecret::Previous));
    assert_eq!(
        old.decision.reason,
        "webhook delivery verified with the previous secret"
    );

    now.store(until + 1, Ordering::SeqCst);
    let late = gateway.receive(&signed("old-secret", "c")).unwrap();
    assert_eq!(late.decision.verdict, Verdict::RejectedInvalidSignature);
    assert_eq!(late.matched_secret, None);
    assert_eq!(secret_files(&dir), 1, "the expired secret's file is gone");
    let new = gateway.receive(&signed("new-secret", "d")).unwrap();
    assert_eq!(new.decision.verdict, Verdict::Accepted);
}

#[test]
fn a_delivery_from_before_the_rotation_is_still_a_replay_after_it() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret("old-secret")))
        .unwrap();
    let mut request = signed("old-secret", "a");
    assert_eq!(
        gateway.verify_delivery(&request).unwrap().verdict,
        Verdict::Accepted
    );
    store
        .rotate_with_grace("wh", &secret("new-secret"), NOW_MS + HOUR_MS, NOW_MS)
        .unwrap();
    // The delivery id is not signed, so a replay can come with another one.
    for (key, id) in [("old-secret", "b"), ("new-secret", "c")] {
        let signature = compute_github_signature(&secret(key), &request.body);
        request
            .headers
            .insert("x-hub-signature-256".to_owned(), signature);
        request
            .headers
            .insert("x-github-delivery".to_owned(), id.to_owned());
        assert_eq!(
            gateway.verify_delivery(&request).unwrap().verdict,
            Verdict::RejectedReplay
        );
    }
}

#[test]
fn a_url_token_and_a_service_token_rotate_too() {
    let (_dir, store) = store();
    let gateway = gateway(&store);
    let token = secret("old-secret");
    let gitlab = WebhookEndpoint::for_sender("gitlab", WebhookSender::GitLabToken, token.clone());
    gateway.register_endpoint(gitlab).unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::bearer_or_path_secret("url", token))
        .unwrap();
    for id in ["gitlab", "url"] {
        store
            .rotate_with_grace(id, &secret("new-secret"), NOW_MS + 1, NOW_MS)
            .unwrap();
    }
    let send = |id: &str, header: &str, value: &str| {
        let headers = BTreeMap::from([(header.to_owned(), value.to_owned())]);
        let request = InboundWebhookRequest::new(id, headers, b"{}".to_vec());
        gateway
            .receive(&request)
            .ok()
            .and_then(|r| r.matched_secret)
    };
    for (id, header) in [
        ("gitlab", "x-gitlab-token"),
        ("url", "x-goat-internal-path-secret"),
    ] {
        assert_eq!(send(id, header, "new-secret"), Some(MatchedSecret::Current));
        assert_eq!(
            send(id, header, "old-secret"),
            Some(MatchedSecret::Previous)
        );
        assert_eq!(send(id, header, "other-secret"), None);
    }
}

#[test]
fn a_save_keeps_the_grace_and_a_secret_set_by_hand_ends_it() {
    let (dir, store) = store();
    let gateway = gateway(&store);
    let endpoint = |key: &str| WebhookEndpoint::github("wh", secret(key));
    let grace = || {
        store
            .load_webhook_endpoint("wh")
            .unwrap()
            .unwrap()
            .grace_until_ms()
    };
    gateway.register_endpoint(endpoint("one")).unwrap();
    let until = NOW_MS + HOUR_MS;
    store
        .rotate_with_grace("wh", &secret("two"), until, NOW_MS)
        .unwrap();
    gateway.register_endpoint(endpoint("two")).unwrap();
    assert_eq!((grace(), secret_files(&dir)), (Some(until), 2));
    gateway.register_endpoint(endpoint("three")).unwrap();
    assert_eq!((grace(), secret_files(&dir)), (None, 1));

    // Only the latest previous secret is kept.
    for key in ["four", "five"] {
        store
            .rotate_with_grace("wh", &secret(key), until, NOW_MS)
            .unwrap();
    }
    assert_eq!(secret_files(&dir), 2);
    assert_eq!(
        gateway
            .verify_delivery(&signed("three", "a"))
            .unwrap()
            .verdict,
        Verdict::RejectedInvalidSignature
    );
    assert!(store.end_grace("wh").unwrap());
    assert!(!store.end_grace("wh").unwrap());
    assert_eq!((grace(), secret_files(&dir)), (None, 1));

    // Another scheme reads a secret another way, so it ends the grace even with the same secret.
    store
        .rotate_with_grace("wh", &secret("six"), until, NOW_MS)
        .unwrap();
    gateway
        .register_endpoint(WebhookEndpoint::slack("wh", secret("six")))
        .unwrap();
    assert_eq!(grace(), None);

    store
        .rotate_with_grace("wh", &secret("seven"), until, NOW_MS)
        .unwrap();
    assert!(gateway.remove_endpoint("wh").unwrap());
    assert_eq!(secret_files(&dir), 0);
}

#[test]
fn a_rotation_refuses_what_it_can_not_do_and_leaves_no_file() {
    use crate::gateway::store::{GatewayStoreError, MAX_SECRET_GRACE_MS};
    let (dir, store) = store();
    let gateway = gateway(&store);
    gateway
        .register_endpoint(WebhookEndpoint::github("wh", secret("one")))
        .unwrap();
    let rotate =
        |id: &str, grace: u64| store.rotate_with_grace(id, &secret("two"), NOW_MS + grace, NOW_MS);
    assert!(rotate("wh", MAX_SECRET_GRACE_MS + 1).is_err());
    assert!(rotate("missing", 1).is_err());
    store.fence_webhook_for_export("wh", "transfer").unwrap();
    assert_eq!(rotate("wh", 1), Err(GatewayStoreError::TransferFenced));
    store
        .release_webhook_export_fence("wh", "transfer")
        .unwrap();
    assert_eq!(secret_files(&dir), 1);
    // Without a grace the old secret ends at once.
    assert_eq!(rotate("wh", 0), Ok(true));
    assert_eq!(secret_files(&dir), 1);
    assert_eq!(
        gateway
            .verify_delivery(&signed("one", "a"))
            .unwrap()
            .verdict,
        Verdict::RejectedInvalidSignature
    );
    assert_eq!(rotate("wh", MAX_SECRET_GRACE_MS), Ok(false));
}

#[test]
fn a_database_from_before_rotations_opens_and_rotates() {
    let (dir, store) = store();
    gateway(&store)
        .register_endpoint(WebhookEndpoint::slack(
            "wh",
            secret("hardening-signing-secret"),
        ))
        .unwrap();
    drop(store);
    let path = dir.path().join("gateway.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "ALTER TABLE webhook_endpoints DROP COLUMN previous_secret_ref; \
         ALTER TABLE webhook_endpoints DROP COLUMN grace_until_ms; \
         DROP TABLE webhook_ingress_rejections; DROP TABLE webhook_get_challenges;",
    )
    .unwrap();
    drop(conn);
    let store = Arc::new(GatewayStore::open(&path).unwrap());
    store
        .rotate_with_grace("wh", &secret("new-secret"), NOW_MS + 1, NOW_MS)
        .unwrap();
    let receipt = gateway(&store)
        .receive(&slack(b"{}", "application/json"))
        .unwrap();
    assert_eq!(receipt.matched_secret, Some(MatchedSecret::Previous));
}

/// The clock is read after the endpoint is loaded and before the delivery is stored, so the rotation starts between.
#[test]
fn once_a_rotation_returns_nothing_proven_with_the_ended_secret_is_stored_any_more() {
    let (_dir, store) = store();
    gateway(&store)
        .register_endpoint(WebhookEndpoint::github("wh", secret("old-secret")))
        .unwrap();
    let (rotated, stored_by_then) = std::sync::mpsc::channel();
    let started = std::sync::atomic::AtomicBool::new(false);
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stored_by_then = Mutex::new(stored_by_then);
    let seen = Arc::new(Mutex::new(None));
    let clock: ClockFn = {
        let (store, seen, armed) = (Arc::clone(&store), Arc::clone(&seen), Arc::clone(&armed));
        Arc::new(move || {
            if armed.load(Ordering::SeqCst) && !started.swap(true, Ordering::SeqCst) {
                let (store, rotated) = (Arc::clone(&store), rotated.clone());
                std::thread::spawn(move || {
                    store
                        .rotate_with_grace("wh", &secret("new-secret"), 0, NOW_MS)
                        .unwrap();
                    let _ = rotated.send(store.pending_webhooks(8).unwrap().len());
                });
                // A rotation that does not wait for this delivery is done by now.
                let early = stored_by_then
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_millis(300));
                *seen.lock().unwrap() = early.ok();
            }
            NOW_MS
        })
    };
    let gateway = WebhookIngressGateway::with_store(clock, Arc::clone(&store)).unwrap();
    armed.store(true, Ordering::SeqCst);
    let first = gateway.verify_delivery(&signed("old-secret", "a")).unwrap();
    assert_eq!(first.verdict, Verdict::Accepted);
    assert_eq!(
        *seen.lock().unwrap(),
        None,
        "the rotation overtook a delivery"
    );
}
