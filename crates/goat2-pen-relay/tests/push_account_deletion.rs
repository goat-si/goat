//! Account deletion through the wired relay: `POST /revocations/push` with reason `account_deleted` erases every push
//! registration of that account, in memory and in the store's files, and of no other account.
#![cfg(unix)]

mod g3_support;
mod p3a_support;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_relay::extensions::push::http::{PushNotifyRequest, push_register_message};
use goat2_pen_relay::extensions::push::service::{PushConfig, PushNotifyResult, PushService};
use goat2_pen_relay::extensions::push::{
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
};
use goat2_pen_relay::policy::Token;
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::policy::revocation::RevocationEvent;
use goat2_pen_relay::policy::sockets::NoSockets;
use goat2_pen_relay::policy::verifier::EntitlementVerifier;
use goat2_pen_relay::{Config, Relay, Wiring};
use tokio::sync::mpsc;

use g3_support::{http_req, make_ent};
use p3a_support::{RustRelay, within};

const SEED: [u8; 32] = [91; 32];
const DELETED: &str = "acct-deleted";
const OTHER: &str = "acct-other";
const DELETED_TOKEN: &str = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4";
const OTHER_TOKEN: &str = "0f0e0d0c0b0a0f0e0d0c0b0a0f0e0d0c";

struct Recorder(mpsc::UnboundedSender<String>);

impl PushProvider for Recorder {
    fn send<'a>(
        &'a self,
        target: &'a PushTarget,
        _: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
        let _ = self.0.send(target.token.clone());
        Box::pin(async { Ok(PushOutcome::Delivered) })
    }
}

struct Env {
    push: Arc<PushService>,
    served: RustRelay,
    sent: mpsc::UnboundedReceiver<String>,
}

fn now_ms() -> i64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(d.as_millis()).unwrap()
}

async fn env(store: &Path, max_revocations: usize) -> Env {
    let pk = SigningKey::from_bytes(&SEED).verifying_key().to_bytes();
    let (tx, sent) = mpsc::unbounded_channel();
    let mut providers: HashMap<String, Arc<dyn PushProvider>> = HashMap::new();
    providers.insert("ios".into(), Arc::new(Recorder(tx)));
    let push = Arc::new(
        PushService::new(PushConfig {
            providers,
            store_path: Some(store.to_path_buf()),
            ..PushConfig::default()
        })
        .unwrap(),
    );
    let mut cfg = Config::default();
    cfg.policy.require_entitlement = true;
    cfg.policy.revocation_admin_token = Token::new("adm".into());
    cfg.policy.max_revocations = max_revocations;
    let relay = Relay::new(
        cfg,
        Wiring {
            entitlements: Some(Arc::new(EntitlementVerifier {
                keys: HashMap::from([("k1".to_owned(), pk.to_vec())]),
                ..EntitlementVerifier::default()
            })),
            push: Some(Arc::clone(&push)),
            ..Wiring::default()
        },
    )
    .unwrap();
    Env {
        push,
        served: p3a_support::serve_with(relay, false, None).await,
        sent,
    }
}

impl Env {
    async fn register(&self, account: &str, device: &str, token: &str) -> (u16, String) {
        let ent = make_ent(&SEED, account, "", "j-phone", &["client"], false, 600);
        self.register_with(account, device, token, &ent).await
    }

    async fn register_with(
        &self,
        account: &str,
        device: &str,
        token: &str,
        ent: &str,
    ) -> (u16, String) {
        let phone = PenIdentity::from_seeds([92; 32], [93; 32]).unwrap();
        let ts = now_ms();
        let msg = push_register_message(device, account, "ios", token, "production", ts);
        let proof = encode_b64url(&phone.sign_ed25519(&msg).unwrap());
        let body = format!(
            r#"{{"deviceId":"{device}","accountId":"{account}","platform":"ios","pushToken":"{token}","environment":"production","signPub":"{}","noisePub":"{}","ts":{ts},"proof":"{proof}"}}"#,
            phone.sign_pub_b64(),
            phone.noise_pub_b64(),
        );
        let (st, _, resp) = http_req(
            &self.served.target.addr(),
            "PUT",
            &format!("/v1/push/devices/{device}"),
            &[("Authorization", &format!("Bearer {ent}"))],
            body.as_bytes(),
        )
        .await;
        (st, resp)
    }

    async fn revoke(&self, account: &str, reason: &str) -> u16 {
        let body = format!(r#"{{"sub":"{account}","reason":"{reason}"}}"#);
        let (st, _, _) = http_req(
            &self.served.target.addr(),
            "POST",
            "/revocations/push",
            &[("Authorization", "Bearer adm")],
            body.as_bytes(),
        )
        .await;
        st
    }

    async fn notify(&self, account: &str, event: &str) -> (u16, String) {
        let host = PenIdentity::from_seeds([94; 32], [95; 32]).unwrap();
        let mut q = PushNotifyRequest {
            account_id: account.into(),
            event_id: event.into(),
            kind: "needs_you".into(),
            ts_ms: now_ms(),
            pub_key: host.sign_pub_b64(),
            ..PushNotifyRequest::default()
        };
        q.signature = encode_b64url(&host.sign_ed25519(&q.signed_message()).unwrap());
        let ent = make_ent(
            &SEED,
            account,
            &host.node_id(),
            "j-host",
            &["uplink"],
            false,
            600,
        );
        let (st, _, resp) = http_req(
            &self.served.target.addr(),
            "POST",
            "/v1/push/notify",
            &[("Authorization", &format!("Bearer {ent}"))],
            &q.to_json(),
        )
        .await;
        (st, resp)
    }
}

fn store_text(store: &Path) -> String {
    let journal = format!("{}.journal", store.display());
    std::fs::read_to_string(store).unwrap() + &std::fs::read_to_string(journal).unwrap()
}

async fn erases_only_the_deleted_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("push.json");
    let mut e = env(&store, 0).await;
    for (account, device, token) in [
        (DELETED, "dev-1", DELETED_TOKEN),
        (DELETED, "dev-2", DELETED_TOKEN),
        (OTHER, "dev-1", OTHER_TOKEN),
    ] {
        let (st, body) = e.register(account, device, token).await;
        assert_eq!(st, 200, "register: {body}");
    }

    assert_eq!(e.revoke(OTHER, "admin_revoke_test").await, 200);
    assert_eq!(
        e.push.stats().registered,
        3,
        "another reason keeps registrations"
    );

    assert_eq!(e.revoke(DELETED, "account_deleted").await, 200);
    assert_eq!(
        e.push.stats().registered,
        1,
        "only the other account's registration stays"
    );
    let disk = store_text(&store);
    assert!(
        !disk.contains(DELETED_TOKEN),
        "the deleted token is still on disk"
    );
    assert!(
        disk.contains(OTHER_TOKEN),
        "the other account's token is gone"
    );

    let (st, body) = e.register(DELETED, "dev-1", DELETED_TOKEN).await;
    assert_eq!((st, body.trim()), (403, "relay entitlement revoked"));
    assert_eq!(e.push.stats().registered, 1);
    let (st, _) = e.notify(DELETED, "ev-1").await;
    assert_eq!(st, 403, "the deleted account's host is refused");
    // An entitlement that looks newer than the deletion (this relay's clock is behind) is refused too.
    let late = Entitlement {
        account_id: DELETED.into(),
        jti: "j-late".into(),
        scopes: vec!["client".into()],
        relay_allowed: true,
        issued_at: now_ms() / 1000 + 60,
        expires_at: now_ms() / 1000 + 600,
        ..Entitlement::default()
    };
    let late = sign_entitlement(&SEED, "k1", &late).unwrap();
    let (st, body) = e
        .register_with(DELETED, "dev-1", DELETED_TOKEN, &late)
        .await;
    assert_eq!((st, body.trim()), (403, "relay entitlement revoked"));
    assert!(e.sent.try_recv().is_err(), "nothing was delivered");
    let _ = e.push.close().await;
}

#[tokio::test]
async fn account_deleted_erases_only_that_accounts_registrations() {
    erases_only_the_deleted_account().await;
}

/// The packaged relay runs on a multi-thread runtime, where the erase must leave the async worker first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_deleted_erases_on_a_multi_thread_runtime() {
    erases_only_the_deleted_account().await;
}

#[tokio::test]
async fn the_other_account_still_gets_its_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir.path().join("push.json"), 0).await;
    assert_eq!(e.register(DELETED, "dev-1", DELETED_TOKEN).await.0, 200);
    assert_eq!(e.register(OTHER, "dev-1", OTHER_TOKEN).await.0, 200);
    assert_eq!(e.revoke(DELETED, "account_deleted").await, 200);
    let (st, body) = e.notify(OTHER, "ev-1").await;
    let res = PushNotifyResult::from_json(body.as_bytes()).unwrap();
    assert_eq!((st, res.accepted), (202, 1));
    let token = within("push delivered", e.sent.recv()).await.unwrap();
    assert_eq!(token, OTHER_TOKEN);
    let _ = e.push.close().await;
}

/// A restart keeps registrations; the replayed event then erases them, and a second restart does not bring them back.
#[tokio::test]
async fn a_replayed_account_deleted_erases_stored_registrations() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("push.json");
    let e = env(&store, 0).await;
    assert_eq!(e.register(DELETED, "dev-1", DELETED_TOKEN).await.0, 200);
    e.push.close().await.unwrap();

    let e = env(&store, 0).await;
    assert_eq!(e.push.stats().registered, 1);
    for _ in 0..2 {
        assert_eq!(e.revoke(DELETED, "account_deleted").await, 200);
    }
    assert!(!store_text(&store).contains(DELETED_TOKEN));
    e.push.close().await.unwrap();

    let e = env(&store, 0).await;
    assert_eq!(e.push.stats().registered, 0);
    let _ = e.push.close().await;
}

/// A failed store write is answered 503, the registration is gone from memory all the same, and sending the event again
/// once writes work erases the files.
#[tokio::test]
async fn a_store_that_cannot_be_rewritten_answers_503() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("push.json");
    let e = env(&store, 0).await;
    assert_eq!(e.register(DELETED, "dev-1", DELETED_TOKEN).await.0, 200);
    // A directory that is not empty cannot be replaced by the new snapshot.
    std::fs::remove_file(&store).unwrap();
    std::fs::create_dir_all(store.join("in-the-way")).unwrap();
    assert_eq!(e.revoke(DELETED, "account_deleted").await, 503);
    assert_eq!(e.push.stats().registered, 0);
    std::fs::remove_dir_all(&store).unwrap();
    assert_eq!(e.revoke(DELETED, "account_deleted").await, 200);
    assert!(!store_text(&store).contains(DELETED_TOKEN));
    let _ = e.push.close().await;
}

#[tokio::test]
async fn a_full_revocation_store_still_erases() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir.path().join("push.json"), 1).await;
    let fill = RevocationEvent {
        jti: "fills-the-store".into(),
        ..RevocationEvent::default()
    };
    e.served
        .relay
        .policy()
        .revoke_jwt(fill, &NoSockets)
        .unwrap();
    assert_eq!(e.register(DELETED, "dev-1", DELETED_TOKEN).await.0, 200);
    assert_eq!(e.revoke(DELETED, "account_deleted").await, 507);
    assert_eq!(e.push.stats().registered, 0);
    let _ = e.push.close().await;
}
