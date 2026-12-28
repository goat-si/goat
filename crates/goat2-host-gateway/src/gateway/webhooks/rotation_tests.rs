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

/// Whether ending a credential finishes while a request that was let in with it is still under way. The gateway reads its
/// clock after it loaded the endpoint and before it decides, so the change is started from there.
fn overtakes(
    store: &Arc<GatewayStore>,
    change: fn(&GatewayStore),
    request: impl FnOnce(&WebhookIngressGateway),
) -> bool {
    use std::sync::atomic::AtomicBool;
    let (armed, early) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (done, finished) = std::sync::mpsc::channel();
    let shared = Mutex::new((finished, None));
    let running = Arc::new(shared);
    let clock: ClockFn = {
        let (store, armed) = (Arc::clone(store), Arc::clone(&armed));
        let (early, running) = (Arc::clone(&early), Arc::clone(&running));
        Arc::new(move || {
            if armed.swap(false, Ordering::SeqCst) {
                let (store, done) = (Arc::clone(&store), done.clone());
                let mut running = running.lock().unwrap();
                running.1 = Some(std::thread::spawn(move || {
                    change(&store);
                    let _ = done.send(());
                }));
                // A change that does not wait for this request is done by now.
                let wait = std::time::Duration::from_millis(300);
                early.store(running.0.recv_timeout(wait).is_ok(), Ordering::SeqCst);
            }
            NOW_MS
        })
    };
    let gateway = WebhookIngressGateway::with_store(clock, Arc::clone(store)).unwrap();
    armed.store(true, Ordering::SeqCst);
    request(&gateway);
    let change = running
        .lock()
        .unwrap()
        .1
        .take()
        .expect("the clock was read");
    change.join().unwrap();
    early.load(Ordering::SeqCst)
}

#[test]
fn nothing_let_in_with_an_ended_credential_goes_on_after_the_change_returned() {
    let (_dir, store) = store();
    let main = gateway(&store);
    let old = || WebhookEndpoint::github("wh", secret("old-secret"));
    let deliver = |id: &'static str| {
        move |gateway: &WebhookIngressGateway| {
            let decision = gateway.verify_delivery(&signed("old-secret", id)).unwrap();
            assert_eq!(decision.verdict, Verdict::Accepted, "{id}");
        }
    };
    main.register_endpoint(old()).unwrap();
    let rotate = |store: &GatewayStore| {
        store
            .rotate_with_grace("wh", &secret("new-secret"), 0, NOW_MS)
            .unwrap();
    };
    assert!(!overtakes(&store, rotate, deliver("rotation")));

    main.register_endpoint(old()).unwrap();
    store
        .rotate_with_grace("wh", &secret("new-secret"), NOW_MS + 1, NOW_MS)
        .unwrap();
    let expire = |store: &GatewayStore| assert_eq!(store.clear_expired_grace(NOW_MS + 2), Ok(1));
    assert!(!overtakes(&store, expire, deliver("expiry")));

    let token = secret("verify-token-0001");
    store.set_get_challenge_token("wh", Some(&token)).unwrap();
    let query = "hub.mode=subscribe&hub.verify_token=verify-token-0001&hub.challenge=1";
    let ask = inbound_request("wh".to_owned(), None, [], Some(query), Vec::new()).unwrap();
    let stop = |store: &GatewayStore| store.set_get_challenge_token("wh", None).unwrap();
    assert!(!overtakes(&store, stop, |gateway| {
        assert_eq!(gateway.answer_get_challenge(&ask).unwrap().body, "1");
    }));

    main.register_endpoint(old()).unwrap();
    let delete = |store: &GatewayStore| store.delete_webhook_endpoint("wh").unwrap();
    assert!(!overtakes(&store, delete, deliver("deletion")));
}
