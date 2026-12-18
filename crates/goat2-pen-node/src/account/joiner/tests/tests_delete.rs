//! Account deletion: the cases of Go's `account_delete_test.go` that run without a live login service, against the
//! seam doubles.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_pen_proto::control::Request;
use zeroize::Zeroizing;

use super::delete::{DELETE_ACCOUNT_CONFIRM_PHRASE, DeleteAccountOptions, DeleteAccountResult};
use super::seams::LoginErr;
use super::testkit::relay_jwt;
use super::testkit::{Fake, Node, lock, node, node_with};
use crate::account::client::{ClientError, HTTPError, Sentinel};
use crate::account::local::{DeleteIntent, LocalAccountState};
use crate::runtime::direct::DirectRequest;
use crate::runtime::ports::{DirectDriver, LinkDriver, RelayPlan};
use crate::runtime::{Core, Install, Lane};

const LOGIN: &str = "https://login.test";

fn confirmed() -> DeleteAccountOptions {
    DeleteAccountOptions {
        confirm: true,
        confirm_phrase: DELETE_ACCOUNT_CONFIRM_PHRASE.into(),
        ..DeleteAccountOptions::default()
    }
}

fn signed_in(n: &Node) {
    *lock(&n.fake.local) = Some(LocalAccountState {
        account_id: "acct".into(),
        login_url: LOGIN.into(),
        entitlement_raw: Zeroizing::new(relay_jwt().into_bytes()),
        push_device_ids: vec!["phone-1".into()],
        ..LocalAccountState::default()
    });
}

async fn delete(n: &Node, o: DeleteAccountOptions) -> (DeleteAccountResult, Option<String>) {
    n.acct
        .delete_account_cascade(&n.acct.joiner.run.clone(), o)
        .await
}

fn steps(r: &DeleteAccountResult) -> Vec<(String, String, String)> {
    r.steps
        .iter()
        .map(|s| (s.step.clone(), s.status.clone(), s.detail.clone()))
        .collect()
}

fn s(step: &str, status: &str, detail: &str) -> (String, String, String) {
    (step.into(), status.into(), detail.into())
}

/// TestDeleteAccountCascadeSixStepsControlOpsAndKeyZeroing: the confirmation, the six steps, the local state and
/// the intent gone, the push devices revoked, the fence and the join cancelled, the relay hold kept.
#[tokio::test]
async fn the_cascade_runs_six_steps_after_an_explicit_confirmation() {
    let n = node(Fake::new(), None, |_| {});
    signed_in(&n);
    n.fake.push_configured.store(true, Ordering::SeqCst);
    let (r, e) = delete(&n, DeleteAccountOptions::default()).await;
    assert!(e.is_none() && r.needs_approval && r.status == "needs_approval");
    assert_eq!(r.account_id, "acct");
    assert!(r.steps.is_empty());
    assert_eq!(
        n.fake.deletes.load(Ordering::SeqCst),
        0,
        "nothing runs before the confirmation"
    );

    n.acct
        .set_account_join_status(Some(super::status::join_status("joining", "a", "b", "f")));
    let fence = n.acct.login_start_fence_now();
    let (r, e) = delete(&n, confirmed()).await;
    assert!(e.is_none(), "{r:?}");
    assert!(r.completed && r.deleted && r.error.is_empty());
    assert_eq!(r.account_id, "acct");
    assert_eq!(
        steps(&r),
        vec![
            s(
                "freeze_admissions",
                "ok",
                "closed=0 pending=0 invites=0 serviceInvites=0 intentPersisted=true"
            ),
            s("delete_remote_account", "ok", "deleted remotely"),
            s(
                "revoke_devices_and_push",
                "ok",
                "clients=0 sessions=0 pushDevices=1"
            ),
            s("unbind_mesh_account", "skipped", "mesh already unbound"),
            s("clear_local_state", "ok", "forgets=0 secretsZeroed=true"),
            s(
                "disconnect_account_uplinks",
                "ok",
                "disconnected relay uplinks (zero-relay mode)"
            ),
        ]
    );
    assert_eq!(*lock(&n.fake.pushed), vec!["phone-1".to_owned()]);
    assert!(lock(&n.fake.local).is_none());
    assert!(
        lock(&n.fake.intent).is_none(),
        "the intent goes once the remote deletion holds"
    );
    assert!(
        n.fake.hold.load(Ordering::SeqCst),
        "a deleted account's gated node keeps its relay hold"
    );
    assert_ne!(
        n.acct.login_start_fence_now(),
        fence,
        "the cascade fences every sign-in started before it"
    );
    assert_eq!(n.acct.account_join_status(), None);
    assert!(!n.acct.is_account_deleting());
    assert_eq!(n.acct.core.relays().halted(), "account-deleted");
}

/// TestDeleteAccountDurableIntentPartialFailureRetryNotFoundAndAdmissionFreeze: a failed remote deletion keeps the
/// intent, the local state and the binding for a retry; the retry of the persisted intent takes a 404 as done.
#[tokio::test]
async fn a_failed_remote_deletion_preserves_everything_and_a_retry_completes() {
    let n = node(Fake::new(), None, |_| {});
    signed_in(&n);
    *lock(&n.fake.delete_result) = Some(LoginErr::Client(ClientError::Http(HTTPError {
        status: 500,
        body: "boom\n".into(),
    })));
    let (r, e) = delete(&n, confirmed()).await;
    assert_eq!(e.as_deref(), Some("login service answered 500: boom"));
    assert_eq!(r.error, "login service answered 500: boom");
    assert!(!r.completed && !r.deleted);
    let blocked = "blocked: remote account deletion failed; local state preserved for retry";
    assert_eq!(
        steps(&r)[1],
        s(
            "delete_remote_account",
            "failed",
            "login service answered 500: boom"
        )
    );
    for st in &steps(&r)[2..] {
        assert_eq!((st.1.as_str(), st.2.as_str()), ("skipped", blocked));
    }
    let intent = lock(&n.fake.intent).clone().unwrap();
    assert_eq!(
        (intent.account_id.as_str(), intent.login_url.as_str()),
        ("acct", LOGIN)
    );
    assert!(!intent.remote_deleted);
    assert!(lock(&n.fake.local).is_some());
    assert!(
        !n.fake.hold.load(Ordering::SeqCst),
        "a deletion that kept the account lifts the hold again"
    );

    *lock(&n.fake.delete_result) = Some(LoginErr::sentinel(Sentinel::AccountNotFound));
    let (r, e) = delete(&n, confirmed()).await;
    assert!(e.is_none(), "{r:?}");
    assert_eq!(
        steps(&r)[1],
        s(
            "delete_remote_account",
            "ok",
            "already deleted remotely (404 on retry of persisted intent)"
        )
    );
    assert!(r.completed);
    assert!(lock(&n.fake.intent).is_none());
}

/// A retry whose intent already holds the remote deletion skips it; an intent of another, deleted account is not
/// reused.
#[tokio::test]
async fn a_finished_remote_deletion_is_not_repeated() {
    let n = node(Fake::new(), None, |_| {});
    signed_in(&n);
    *lock(&n.fake.intent) = Some(DeleteIntent {
        account_id: "acct".into(),
        login_url: LOGIN.into(),
        started_at_ms: 1,
        remote_deleted: true,
    });
    let (r, _) = delete(&n, confirmed()).await;
    assert_eq!(
        steps(&r)[1],
        s(
            "delete_remote_account",
            "skipped",
            "already deleted remotely in prior attempt"
        )
    );
    assert_eq!(n.fake.deletes.load(Ordering::SeqCst), 0);

    signed_in(&n);
    *lock(&n.fake.intent) = Some(DeleteIntent {
        account_id: "old".into(),
        remote_deleted: true,
        ..DeleteIntent::default()
    });
    let (r, _) = delete(
        &n,
        DeleteAccountOptions {
            account_id: "acct".into(),
            ..confirmed()
        },
    )
    .await;
    assert_eq!(
        steps(&r)[1],
        s("delete_remote_account", "ok", "deleted remotely")
    );
    assert_eq!(r.account_id, "acct");
}

/// Nothing bound remotely: the remote step is skipped and its intent persisted as done before the wipe.
#[tokio::test]
async fn nothing_bound_remotely_skips_the_remote_step() {
    let n = node(Fake::new(), None, |_| {});
    let (r, e) = delete(&n, confirmed()).await;
    assert!(e.is_none(), "{r:?}");
    assert_eq!(
        steps(&r)[1],
        s(
            "delete_remote_account",
            "skipped",
            "no login service or account id configured"
        )
    );
    assert_eq!(
        steps(&r)[2],
        s(
            "revoke_devices_and_push",
            "skipped",
            "push revoker not configured (clients=0 sessions=0 pushDevices=0)"
        )
    );
    assert!(lock(&n.fake.intent).is_none());
    assert!(n.fake.intent_saves.load(Ordering::SeqCst) >= 2);
}

/// An entitled node with no login URL cannot delete its remote account: it refuses to orphan it.
#[tokio::test]
async fn an_entitled_node_without_a_login_url_refuses() {
    let n = node(Fake::new(), None, |_| {});
    signed_in(&n);
    lock(&n.fake.local).as_mut().unwrap().login_url.clear();
    let (r, e) = delete(&n, confirmed()).await;
    let want = "cannot delete remote account without login URL and account ID";
    assert_eq!(e.as_deref(), Some(want));
    assert_eq!(steps(&r)[1], s("delete_remote_account", "failed", want));
    assert!(lock(&n.fake.local).is_some());
}

/// A gated node whose relay hold cannot be persisted deletes nothing.
#[tokio::test]
async fn a_hold_that_cannot_be_persisted_deletes_nothing() {
    let n = node(Fake::new(), None, |_| {});
    signed_in(&n);
    *lock(&n.fake.hold_err) = Some("disk full".into());
    let (r, e) = delete(&n, confirmed()).await;
    assert_eq!(e.as_deref(), Some("disk full"));
    assert_eq!(steps(&r)[0], s("freeze_admissions", "failed", "disk full"));
    for st in &steps(&r)[1..] {
        assert_eq!(
            st.2,
            "blocked: the relay hold could not be persisted; nothing deleted"
        );
    }
    assert_eq!(n.fake.deletes.load(Ordering::SeqCst), 0);
    assert_eq!(n.fake.intent_saves.load(Ordering::SeqCst), 0);
    assert!(lock(&n.fake.local).is_some());
}

/// One deletion at a time.
#[tokio::test]
async fn a_second_deletion_is_refused_while_one_runs() {
    let n = node(Fake::new(), None, |_| {});
    n.acct.shared.deleting.store(true, Ordering::SeqCst);
    let (r, e) = delete(&n, confirmed()).await;
    assert_eq!(
        e.as_deref(),
        Some("this account is currently being deleted")
    );
    assert_eq!(r.error, "this account is currently being deleted");
    assert!(r.steps.is_empty());
}

/// TestAccountLoginAndLogoutControlOps (account.delete's half): the op always answers the full result, its error
/// filled in.
#[tokio::test]
async fn the_delete_op_answers_the_full_result() {
    let n = node(Fake::new(), None, |_| {});
    signed_in(&n);
    let line = super::ops::answer(
        &n.acct,
        &Request::decode(br#"{"op":"account.delete"}"#).unwrap(),
    )
    .await;
    assert_eq!(
        String::from_utf8(line).unwrap(),
        "{\"accountId\":\"acct\",\"completed\":false,\"deleted\":false,\"needsApproval\":true,\"status\":\"needs_approval\",\"message\":\"Account deletion is irreversible; confirm explicitly before deleting.\"}\n"
    );
    *lock(&n.fake.delete_result) = Some(LoginErr::Client(ClientError::Http(HTTPError {
        status: 503,
        body: "down".into(),
    })));
    let req = Request::decode(
        br#"{"op":"account.delete","confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#,
    )
    .unwrap();
    let line = String::from_utf8(super::ops::answer(&n.acct, &req).await).unwrap();
    assert!(line.starts_with("{\"accountId\":\"acct\",\"completed\":false,\"deleted\":false,\"error\":\"login service answered 503: down\",\"steps\":["), "{line}");
    assert!(line.ends_with("]}\n"));
}

/// Counts the runtime's relay and direct driver stops.
#[derive(Default)]
struct Drivers {
    link_stops: Mutex<Vec<String>>,
    direct_stops: AtomicUsize,
}

struct DriversLane(Arc<Drivers>);

impl LinkDriver for Drivers {
    fn start(&self, _core: &Arc<Core>, _plan: &RelayPlan) {}
    fn stop(&self, _core: &Arc<Core>, why: &str) {
        lock(&self.link_stops).push(why.to_owned());
    }
}

impl DirectDriver for Drivers {
    fn start(&self, _core: &Arc<Core>, _request: &DirectRequest) {}
    fn stop(&self, _core: &Arc<Core>) {
        self.direct_stops.fetch_add(1, Ordering::SeqCst);
    }
}

impl Lane for DriversLane {
    fn name(&self) -> &'static str {
        "test-drivers"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::clone(&self.0) as Arc<dyn LinkDriver>)?;
        at.direct(Arc::clone(&self.0) as Arc<dyn DirectDriver>)
    }
}

/// TestDeleteAccountCascade step 6 (account.go:2324-2329, daemon.go:1097-1108): a completed deletion stops the relay
/// uplinks as `account-deleted` and publishes them, and leaves direct discovery running.
#[tokio::test]
async fn a_deletion_stops_the_relay_uplinks_only() {
    let drivers = Arc::new(Drivers::default());
    let n = node_with(
        Fake::new(),
        None,
        |_| {},
        &[&DriversLane(Arc::clone(&drivers))],
    );
    signed_in(&n);
    let (r, e) = delete(&n, confirmed()).await;
    assert!(e.is_none() && r.completed, "{r:?}");
    assert_eq!(
        steps(&r).last().unwrap(),
        &s(
            "disconnect_account_uplinks",
            "ok",
            "disconnected relay uplinks (zero-relay mode)"
        )
    );
    assert_eq!(n.acct.core.relays().halted(), "account-deleted");
    assert!(
        lock(&drivers.link_stops)
            .iter()
            .any(|w| w == "account-deleted"),
        "{:?}",
        lock(&drivers.link_stops)
    );
    assert_eq!(
        drivers.direct_stops.load(Ordering::SeqCst),
        0,
        "direct discovery keeps running"
    );
}
