//! Review round 1 of the P2-2b wiring (C4), finding B: a `service.invite` or a non-empty `service.clients` that read
//! the account's deleting flag before an account deletion began, and was held while the deletion swept the book
//! (`clearServiceInvites`, `revokeAllServiceClientsWithIDs`, `account.go:2364-2407`), is refused when it is decided,
//! with Go's text for a deleting node (`clientops.go:315,458`), and leaves no invite, PSK or list behind. Each op is
//! held at a barrier the test releases: an invite in its direct candidate lookup (a [`DirectCandidates`] that waits),
//! a list right after the op read the flag (a [`ClientEvents`] that waits once its reading is taken).
//!
//! Each test names, in its doc comment, what it fails on without the fix.
#![cfg(unix)]

#[path = "p2h2_support.rs"]
mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use futures_util::future::BoxFuture;
use goat2_pen_node::clients::Clients;
use goat2_pen_node::services::{ClientEvents, DirectCandidates, ServicesConfig};
use goat2_pen_proto::control::holder::{HolderClient, REFUSED_ACCOUNT_DELETING};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::noise::{KIND_JOIN, KIND_SESSION, SessionPayload};
use serde_json::{Value, json};
use support::*;
use tokio::sync::Notify;

/// A barrier: the held side signals `entered` and waits for `release`.
#[derive(Default)]
struct Barrier {
    entered: Notify,
    release: Notify,
}

impl Barrier {
    async fn entered(&self) {
        tokio::time::timeout(WAIT, self.entered.notified())
            .await
            .expect("the op reached the barrier");
    }
}

/// Direct candidates that wait at `barrier`, then answer one address.
fn held_candidates(barrier: Arc<Barrier>) -> DirectCandidates {
    Arc::new(move |_core| {
        let barrier = Arc::clone(&barrier);
        Box::pin(async move {
            barrier.entered.notify_one();
            barrier.release.notified().await;
            vec!["192.0.2.1:7000".to_owned()]
        })
    })
}

/// The clients lane as the services lane's hook, except that once armed, the next `account_deleting` reading is taken
/// and then held (the op's thread blocks) until the test sends on `release`; the reading taken before the hold is
/// answered, as an op that sampled the flag and was then paused. The hold is bounded by [`WAIT`] and fails explicitly
/// when no release came, so a regression that holds the services book while sampling (which the test's deletion then
/// waits for) ends in a failure instead of a hang.
struct HeldReading {
    inner: Arc<Clients>,
    armed: AtomicBool,
    entered: Arc<Notify>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ClientEvents for HeldReading {
    fn account_deleting(&self) -> bool {
        let reading = self.inner.account_deleting();
        if self.armed.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            let released = self.release.lock().unwrap().recv_timeout(WAIT);
            assert!(
                released.is_ok(),
                "the held reading was never released (the deletion did not run while the op was held)"
            );
        }
        reading
    }
    fn registration_ended<'a>(&'a self, reg: &'a str) -> BoxFuture<'a, ()> {
        ClientEvents::registration_ended(&*self.inner, reg)
    }
    fn clients_changed<'a>(
        &'a self,
        reg: &'a str,
        list: &'a [HolderClient],
        dropped_ids: &'a [String],
    ) -> BoxFuture<'a, ()> {
        ClientEvents::clients_changed(&*self.inner, reg, list, dropped_ids)
    }
    fn revoke_all_clients(&self) -> BoxFuture<'_, usize> {
        ClientEvents::revoke_all_clients(&*self.inner)
    }
}

/// The holder's answer to a refused op, with the op's echoed member (`opRefusal`'s `extra`).
fn refused(op: &str, echo: (&str, Value)) -> Value {
    let mut v = json!({"t": "refused", "op": op, "reason": REFUSED_ACCOUNT_DELETING});
    v[echo.0] = echo.1;
    v
}

/// What the deletion does between the op's reading and its decision.
#[derive(Clone, Copy, Debug)]
enum Deletion {
    /// The flag is raised, both sweeps run and the flag is lowered (the deletion ended): only the book's epoch shows it.
    SweptAndEnded,
    /// The flag is raised and no sweep ran yet: only the live flag shows it.
    Begun,
}

async fn run_deletion(h: &H2, d: Deletion) {
    h.account.deleting.store(true, Ordering::SeqCst);
    if let Deletion::SweptAndEnded = d {
        h.services.clear_service_invites();
        h.services.revoke_all_service_clients_with_ids().await;
        h.account.deleting.store(false, Ordering::SeqCst);
    }
}

/// A `service.invite` held in its direct candidate lookup while a deletion runs is refused with Go's text and leaves
/// no invite: nothing is counted by a later `clearServiceInvites`, the node is not reachable for a phone, and a
/// pairing with the invite's PSK is refused (4401). Fails without the decision under the book's lock: the stale
/// reading publishes the invite (`SweptAndEnded` fails without the epoch, `Begun` without the live flag).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invite_held_across_an_account_deletion_is_refused() {
    for d in [Deletion::SweptAndEnded, Deletion::Begun] {
        let barrier = Arc::new(Barrier::default());
        let cfg = ServicesConfig {
            direct_candidates: Some(held_candidates(Arc::clone(&barrier))),
            ..ServicesConfig::default()
        };
        let wrap: WrapEvents = Box::new(|c: Arc<Clients>| c as Arc<dyn ClientEvents>);
        let h = H2::start_full(None, cfg, Some(wrap)).await;
        let mut holder = h.register().await;
        let id = encode_b64url(&[3u8; 12]);
        let psk = [2u8; 32];
        holder
            .send(&json!({"op": "service.invite", "id": id, "psk": encode_b64url(&psk), "expiresAt": now_ms() + 300_000}))
            .await;
        barrier.entered().await;
        tokio::time::timeout(WAIT, run_deletion(&h, d))
            .await
            .expect("the deletion ran while the invite was held");
        barrier.release.notify_one();
        assert_eq!(
            holder.json().await,
            refused("service.invite", ("id", json!(id))),
            "{d:?}"
        );
        h.account.deleting.store(false, Ordering::SeqCst);
        assert!(!h.services.phone_reachable(now_ms()), "{d:?}");
        assert_eq!(
            h.services.clear_service_invites(),
            0,
            "{d:?}: no invite left"
        );
        let pair = SessionPayload::service_pair(&id, "goat2");
        assert_eq!(
            h.open(
                &PenIdentity::generate().unwrap(),
                KIND_JOIN,
                &pair,
                Some(psk)
            )
            .await
            .err(),
            Some(Refused::Code(4401)),
            "{d:?}"
        );
        // The refusal is not sticky: the next invite, read after the deletion, is published.
        holder
            .send(&json!({"op": "service.invite", "id": id, "psk": encode_b64url(&psk), "expiresAt": now_ms() + 300_000}))
            .await;
        barrier.entered().await;
        barrier.release.notify_one();
        assert_eq!(
            holder.json().await,
            json!({"t": "invite", "id": id, "direct": ["192.0.2.1:7000"]}),
            "{d:?}"
        );
        assert!(h.services.phone_reachable(now_ms()), "{d:?}");
        h.node.stop().await;
    }
}

/// A non-empty `service.clients` held right after it read the deleting flag, while a deletion runs, is refused with
/// Go's text and leaves no list: its client is not listed and its phone is not admitted. Fails without the decision
/// under the book's lock: the stale reading applies the list (`SweptAndEnded` fails without the epoch, `Begun`
/// without the live flag).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_list_held_across_an_account_deletion_is_refused() {
    for d in [Deletion::SweptAndEnded, Deletion::Begun] {
        let entered = Arc::new(Notify::new());
        let (release, rx) = mpsc::channel::<()>();
        let armed = Arc::new(Mutex::new(None::<Arc<HeldReading>>));
        let (e, a) = (Arc::clone(&entered), Arc::clone(&armed));
        let wrap: WrapEvents = Box::new(move |c: Arc<Clients>| {
            let held = Arc::new(HeldReading {
                inner: c,
                armed: AtomicBool::new(false),
                entered: e,
                release: Mutex::new(rx),
            });
            *a.lock().unwrap() = Some(Arc::clone(&held));
            held as Arc<dyn ClientEvents>
        });
        let h = H2::start_full(None, ServicesConfig::default(), Some(wrap)).await;
        let held = armed.lock().unwrap().clone().unwrap();
        let mut holder = h.register().await;
        let phone = PenIdentity::generate().unwrap();
        let entry = H::entry(&phone);
        held.armed.store(true, Ordering::SeqCst);
        let list = json!({"op": "service.clients", "gen": 1, "clients": [
            {"id": entry.id, "noisePub": entry.noise_pub, "signPub": entry.sign_pub}
        ]});
        holder.send(&list).await;
        tokio::time::timeout(WAIT, entered.notified())
            .await
            .expect("the op read the flag");
        tokio::time::timeout(WAIT, run_deletion(&h, d))
            .await
            .expect("the deletion ran while the list was held");
        release.send(()).unwrap();
        assert_eq!(
            holder.json().await,
            refused("service.clients", ("gen", json!(1))),
            "{d:?}"
        );
        h.account.deleting.store(false, Ordering::SeqCst);
        assert_eq!(h.services.client_by_id(&entry.id), None, "{d:?}");
        assert!(!h.services.phone_reachable(now_ms()), "{d:?}");
        assert!(
            h.open(
                &phone,
                KIND_SESSION,
                &SessionPayload::service("goat2", true),
                None
            )
            .await
            .is_err(),
            "{d:?}"
        );
        // The refusal is not sticky: the same list, read after the deletion, is applied.
        holder.send(&list).await;
        assert_eq!(
            holder.json().await,
            json!({"t": "clients", "gen": 1}),
            "{d:?}"
        );
        assert_eq!(h.services.client_by_id(&entry.id), Some(entry), "{d:?}");
        h.node.stop().await;
    }
}
