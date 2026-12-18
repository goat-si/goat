//! Vouch: the cases of Go's `vouch_test.go` that run without a live login service, against the seam doubles and a
//! bound view (D7a keeps a bound mesh out of a scratch home, so the pass reads a test view).

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_pen_proto::identity::node_id;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::Account as MeshAccount;
use goat2_pen_proto::mesh::view::{Member, View};
use zeroize::Zeroizing;

use super::seams::LoginErr;
use super::testkit::relay_jwt;
use super::testkit::{Fake, Node, lock, node};
use super::vouch::{Entry, VOUCHES_FILE};
use crate::account::client::{ClientError, DeviceLimitError, VouchError, VouchResult};
use crate::account::local::LocalAccountState;

const LOGIN: &str = "https://login.test";

fn m(seed: u8) -> Member {
    let sign = [seed; 32];
    Member {
        node_id: node_id(&sign),
        sign_pub: b64::encode(&sign),
        noise_pub: b64::encode(&[seed.wrapping_add(100); 32]),
        name: format!("m{seed}"),
        ..Member::default()
    }
}

/// A view bound to `acct` with this node and `others`.
fn bound_view(n: &Node, others: &[Member]) -> View {
    let mut members = BTreeMap::new();
    let me = Member {
        node_id: n.acct.id.node_id(),
        sign_pub: n.acct.id.sign_pub_b64(),
        noise_pub: n.acct.id.noise_pub_b64(),
        name: "node-a".into(),
        ..Member::default()
    };
    members.insert(me.sign_pub.clone(), me);
    for o in others {
        members.insert(o.sign_pub.clone(), o.clone());
    }
    View {
        mesh_id: "mesh-1".into(),
        members,
        account: Some(MeshAccount {
            login_url: LOGIN.into(),
            account_id: "acct".into(),
            sub: "sub".into(),
            ..MeshAccount::default()
        }),
        ..View::default()
    }
}

/// A signed-in voucher node whose pass reads `view` (replaceable by the test).
fn voucher(fake: Fake) -> (Node, Arc<Mutex<Arc<View>>>) {
    let view: Arc<Mutex<Arc<View>>> = Arc::new(Mutex::new(Arc::new(View::default())));
    let v = Arc::clone(&view);
    let n = node(fake, None, |o| {
        o.test_view = Some(Arc::new(move || Arc::clone(&lock(&v))));
    });
    *lock(&n.fake.local) = Some(LocalAccountState {
        account_id: "acct".into(),
        login_url: LOGIN.into(),
        entitlement_raw: Zeroizing::new(relay_jwt().into_bytes()),
        ..LocalAccountState::default()
    });
    (n, view)
}

fn journal(n: &Node) -> String {
    String::from_utf8(std::fs::read(n.home.path(VOUCHES_FILE)).unwrap()).unwrap()
}

/// TestSignedInLeaderVouchesInviteMember and TestVouchReconcilesAfterSixHours (the wait).
#[tokio::test]
async fn a_signed_in_leader_vouches_every_other_member_once() {
    let (n, view) = voucher(Fake::new());
    let (a, b) = (m(1), m(2));
    *lock(&view) = Arc::new(bound_view(&n, &[a.clone(), b.clone()]));
    let p = n.acct.vouch_members(false, "").await;
    assert!(!p.failed);
    let mut sent = lock(&n.fake.vouches).clone();
    sent.sort();
    let mut want = vec![a.node_id.clone(), b.node_id.clone()];
    want.sort();
    assert_eq!(sent, want);
    assert!(journal(&n).contains("\"state\": \"vouched\""));
    // Vouched members wait six hours; the pass itself runs again at its 15 minute interval.
    let p = n.acct.vouch_members(true, "").await;
    assert_eq!(lock(&n.fake.vouches).len(), 2);
    assert_eq!(p.next, Duration::from_secs(15 * 60));
    let st = n.acct.mesh_vouch_status("acct", &lock(&view)).unwrap();
    assert_eq!((st.vouched, st.limit_reached, st.pending), (2, 0, 0));
}

/// TestVouchForgottenWaitsDespiteViewChange, and a device limit retried on a view change.
#[tokio::test]
async fn forgotten_waits_and_a_limit_is_retried_on_a_view_change() {
    let (n, view) = voucher(Fake::new());
    let a = m(1);
    *lock(&view) = Arc::new(bound_view(&n, std::slice::from_ref(&a)));
    lock(&n.fake.vouch_results).push_back(Err(LoginErr::Client(ClientError::Vouch(VouchError {
        code: "member_forgotten".into(),
        status: 403,
        ..VouchError::default()
    }))));
    let p = n.acct.vouch_members(false, "").await;
    assert!(!p.failed);
    assert!(p.next <= Duration::from_secs(600));
    n.acct.vouch_members(true, "").await;
    assert_eq!(
        lock(&n.fake.vouches).len(),
        1,
        "a forgotten member waits ten minutes, view change or not"
    );

    let (n, view) = voucher(Fake::new());
    *lock(&view) = Arc::new(bound_view(&n, std::slice::from_ref(&a)));
    lock(&n.fake.vouch_results).push_back(Err(LoginErr::Client(ClientError::DeviceLimit(
        DeviceLimitError {
            limit: 3,
            active_hosts: 3,
            ..DeviceLimitError::default()
        },
    ))));
    n.acct.vouch_members(false, "").await;
    n.acct.vouch_members(false, "").await;
    assert_eq!(lock(&n.fake.vouches).len(), 1);
    n.acct.vouch_members(true, "").await;
    assert_eq!(
        lock(&n.fake.vouches).len(),
        2,
        "a limit is retried when the view changed"
    );
    let st = n.acct.mesh_vouch_status("acct", &lock(&view)).unwrap();
    assert_eq!((st.vouched, st.limit_reached), (1, 0));
}

/// An ineligible voucher stops vouching with the same account and token; a mismatched answer is a failure.
#[tokio::test]
async fn an_ineligible_voucher_stops_and_a_mismatch_fails() {
    let (n, view) = voucher(Fake::new());
    *lock(&view) = Arc::new(bound_view(&n, &[m(1)]));
    lock(&n.fake.vouch_results).push_back(Err(LoginErr::Client(ClientError::Vouch(VouchError {
        code: "voucher_not_eligible".into(),
        status: 403,
        ..VouchError::default()
    }))));
    let p = n.acct.vouch_members(false, "").await;
    assert!(p.ineligible.starts_with("acct:"));
    let again = n.acct.vouch_members(false, &p.ineligible).await;
    assert_eq!(again.ineligible, p.ineligible);
    assert_eq!(lock(&n.fake.vouches).len(), 1);

    let (n, view) = voucher(Fake::new());
    *lock(&view) = Arc::new(bound_view(&n, &[m(1)]));
    lock(&n.fake.vouch_results).push_back(Ok(VouchResult {
        node_id: "other".into(),
        mesh_id: "mesh-1".into(),
        ..VouchResult::default()
    }));
    assert!(n.acct.vouch_members(false, "").await.failed);
}

/// TestVouchRemovalRaceQueuesAnotherForget and TestVouchInterruptedAfterCommitForgetsRemovedMember: a member that
/// leaves while its registration may have committed gets a forget queued, and leaves the journal.
#[tokio::test]
async fn a_member_removed_during_its_vouch_is_forgotten() {
    let view: Arc<Mutex<Arc<View>>> = Arc::new(Mutex::new(Arc::new(View::default())));
    let (v, v2) = (Arc::clone(&view), Arc::clone(&view));
    let n = node(Fake::new(), None, |o| {
        o.test_view = Some(Arc::new(move || Arc::clone(&lock(&v))));
        o.after_vouch = Some(Arc::new(move |_id: &str| {
            let mut cur = (*lock(&v2)).as_ref().clone();
            cur.members.retain(|_, m| m.name != "m1");
            *lock(&v2) = Arc::new(cur);
        }));
    });
    *lock(&n.fake.local) = Some(LocalAccountState {
        account_id: "acct".into(),
        login_url: LOGIN.into(),
        entitlement_raw: Zeroizing::new(relay_jwt().into_bytes()),
        ..LocalAccountState::default()
    });
    let a = m(1);
    *lock(&view) = Arc::new(bound_view(&n, std::slice::from_ref(&a)));
    n.acct.vouch_members(false, "").await;
    let forgets = lock(&n.fake.forgets).clone();
    assert_eq!(forgets.len(), 1);
    assert_eq!(forgets[0].node_id, a.node_id);
    assert_eq!(forgets[0].login_url, LOGIN);
    assert!(!journal(&n).contains(&a.node_id));
}

/// TestVouchPassesNeverOverlapAnInFlightRequest.
#[tokio::test]
async fn vouch_passes_never_overlap() {
    let fake = Fake {
        vouch_gate: Some(tokio::sync::watch::channel(false).0),
        ..Fake::new()
    };
    let (n, view) = voucher(fake);
    *lock(&view) = Arc::new(bound_view(&n, &[m(1), m(2)]));
    let a1 = Arc::clone(&n.acct);
    let a2 = Arc::clone(&n.acct);
    let p1 = tokio::spawn(async move { a1.vouch_members(false, "").await });
    let p2 = tokio::spawn(async move { a2.vouch_members(true, "").await });
    // discipline-allow: test-fixed-sleep lets both passes reach the gate; the overlap bound and the journal hold however far they got
    tokio::time::sleep(Duration::from_millis(50)).await;
    n.fake.vouch_gate.as_ref().unwrap().send_replace(true);
    p1.await.unwrap();
    p2.await.unwrap();
    assert_eq!(n.fake.vouch_max.load(Ordering::SeqCst), 1);
    assert_eq!(
        lock(&n.fake.vouches).len(),
        2,
        "the second pass found both vouched"
    );
}

/// TestForgetQueuedDuringForgetSurvivesCompletion's journal half: a sign-out keeps only the requests on the wire.
#[tokio::test]
async fn clearing_the_journal_keeps_requests_on_the_wire() {
    let (n, _view) = voucher(Fake::new());
    {
        let mut b = n.acct.joiner.vouch.lock().unwrap();
        b.journal.account_id = "acct".into();
        b.journal.nodes.insert(
            "x".into(),
            Entry {
                state: "sending".into(),
                at: 1,
            },
        );
        b.journal.nodes.insert(
            "y".into(),
            Entry {
                state: "vouched".into(),
                at: 2,
            },
        );
    }
    n.acct.clear_vouches_locked();
    let j = journal(&n);
    assert!(
        j.contains("\"x\"") && !j.contains("\"y\"") && j.contains("\"accountId\": \"acct\""),
        "{j}"
    );
    {
        let mut b = n.acct.joiner.vouch.lock().unwrap();
        b.journal.nodes.clear();
    }
    n.acct.clear_vouches_locked();
    assert_eq!(
        journal(&n),
        "{\n  \"accountId\": \"\",\n  \"nodes\": {}\n}\n"
    );
}

/// A vouched member never vouches (the registry refuses it) and has nothing to report; a node without a relay-allowed
/// token or with another account than the binding's does not vouch.
#[tokio::test]
async fn only_an_eligible_voucher_vouches() {
    let (n, view) = voucher(Fake::new());
    *lock(&view) = Arc::new(bound_view(&n, &[m(1)]));
    lock(&n.fake.local).as_mut().unwrap().mesh_vouched = true;
    n.acct.vouch_members(false, "").await;
    assert!(n.acct.mesh_vouch_status("acct", &lock(&view)).is_none());
    lock(&n.fake.local).as_mut().unwrap().mesh_vouched = false;
    lock(&n.fake.local).as_mut().unwrap().entitlement_raw = Zeroizing::new(b"refused.jwt".to_vec());
    n.acct.vouch_members(false, "").await;
    lock(&n.fake.local).as_mut().unwrap().entitlement_raw =
        Zeroizing::new(relay_jwt().into_bytes());
    lock(&n.fake.local).as_mut().unwrap().account_id = "another".into();
    n.acct.vouch_members(false, "").await;
    assert!(lock(&n.fake.vouches).is_empty());
    n.fake.hold.store(true, Ordering::SeqCst);
    lock(&n.fake.local).as_mut().unwrap().account_id = "acct".into();
    n.acct.vouch_members(false, "").await;
    assert!(
        lock(&n.fake.vouches).is_empty(),
        "a deletion hold stops vouching"
    );
}

/// TestMeshVouchLoop's timer (vouch.go:123-167): unrelated bus events (link changes every 5 min) do not push the next
/// pass back. Over 20 minutes on a paused clock the loop runs its first pass and the one 15 min later either way.
#[tokio::test(start_paused = true)]
async fn link_events_keep_the_vouch_deadline() {
    for with_events in [false, true] {
        let (n, view) = voucher(Fake::new());
        *lock(&view) = Arc::new(bound_view(&n, &[]));
        let a = Arc::clone(&n.acct);
        let stop = n.acct.core.bus().stop_signal();
        let task = tokio::spawn(async move { a.mesh_vouch_loop(stop).await });
        for _ in 0..4 {
            // discipline-allow: test-fixed-sleep a paused clock: virtual time, no wall-clock wait
            tokio::time::sleep(Duration::from_secs(5 * 60)).await;
            if with_events {
                n.acct
                    .core
                    .bus()
                    .emit(crate::runtime::bus::Event::LinkChanged);
            }
        }
        // discipline-allow: test-fixed-sleep a paused clock: virtual time, no wall-clock wait
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            n.acct.joiner.vouch_passes.load(Ordering::SeqCst),
            2,
            "with_events={with_events}"
        );
        task.abort();
    }
}
