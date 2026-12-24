//! The account join flow from a fresh sign-in: the cases of Go's `account_join_test.go` and
//! `account_fleet_reset_test.go` that run without a live login service and live members, against the seam doubles.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::close_code;
use goat2_pen_proto::identity::{PenIdentity, node_id};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::noise::PqMode;

use super::dial::{AccountDialer, DialCtx};
use super::login::{AccountLoginResult, build_local_account_state};
use super::race::{JoinCtx, JoinFail, Reach};
use super::seams::{Lanes, LoginErr, Seams as _};
use super::status::{AccountMeshJoinStatus, FLEET_RESET_HELP_URL, device_pub_key_hash};
use super::testkit::{Fake, Node, PipeDialer, lock, node, relay_jwt, token};
use crate::account::admission::AccountOutcome;
use crate::account::client::{OfferedMember, OfferedMesh, Start, Token};
use crate::membership::{JoinError, MeshLink, SessionError};

const TARGET: &str = "mesh-of-the-account";

fn member(seed: u8, name: &str) -> OfferedMember {
    let sign = [seed; 32];
    OfferedMember {
        device_kind: String::new(),
        node_id: node_id(&sign),
        sign_pub: b64::encode(&sign),
        noise_pub: b64::encode(&[seed.wrapping_add(1); 32]),
        name: name.into(),
    }
}

fn offered(members: Vec<OfferedMember>) -> Token {
    Token {
        mesh: Some(OfferedMesh {
            mesh_id: TARGET.into(),
            members: Some(members),
        }),
        ..token("acct-1")
    }
}

/// Signs in with `tok` and returns the completion's answer.
async fn sign_in(n: &Node, tok: Token) -> Result<AccountLoginResult, LoginErr> {
    n.fake.answer(Ok(tok));
    let ctx = n.acct.joiner.run.clone();
    let s = n
        .acct
        .account_login(&ctx, "google", "", false)
        .await
        .unwrap();
    let st = Start {
        device_code: s.device_code,
        expires_in: 600,
        ..Start::default()
    };
    tokio::time::timeout(
        Duration::from_secs(10),
        n.acct
            .account_login_complete_device_with_options(&ctx, "google", "", st, false),
    )
    .await
    .expect("the sign-in ended")
}

fn join_status(r: &AccountLoginResult) -> AccountMeshJoinStatus {
    r.mesh_join.clone().expect("a join status")
}

fn assert_nothing_registered(n: &Node) {
    assert_eq!(
        n.fake.registers.load(Ordering::SeqCst),
        0,
        "the solo mesh is never registered"
    );
    assert_eq!(
        n.fake.sets.load(Ordering::SeqCst),
        0,
        "no local account state before the join"
    );
    assert!(lock(&n.fake.binds).is_empty());
}

/// TestDaemonAccountLoginFailClosedOnNonSoloMesh: a blocker (here a live machine invite) fails closed before any
/// member is dialed.
#[tokio::test]
async fn a_non_solo_mesh_fails_closed_before_dialing() {
    let dialer = Arc::new(PipeDialer::new());
    let n = node(Fake::new(), Some(dialer.clone()), |_| {});
    n.fake.any_live.store(true, Ordering::SeqCst);
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "conflict_non_solo");
    assert_eq!(st.blocker, "active_join_invite");
    assert_eq!(st.target_mesh_id, TARGET);
    assert_eq!(st.mesh_id, n.acct.core.view().mesh_id);
    assert_eq!(
        st.reason,
        super::status::solo_mesh_blocker_message("active_join_invite", TARGET)
    );
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 0);
    assert_nothing_registered(&n);
    assert_eq!(n.acct.account_join_status(), Some(st));
}

/// TestDaemonSignInToAnAccountWithAnEmptyFleetNamesTheReset.
#[tokio::test]
async fn an_empty_fleet_names_the_reset() {
    let n = node(Fake::new(), None, |_| {});
    let r = sign_in(&n, offered(Vec::new())).await.unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "waiting_for_online_member");
    assert!(st.requires_sign_in && st.can_retry);
    assert!(
        st.reason.contains(TARGET) && st.reason.contains(FLEET_RESET_HELP_URL),
        "{}",
        st.reason
    );
    assert_nothing_registered(&n);
}

/// TestDaemonAccountLoginDeniedBlocksFor24h...: a member's refusal is a hard refusal, never a solo registration.
#[tokio::test]
async fn a_members_refusal_is_reported_and_nothing_registers() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.join_outcome) = Some(Err(JoinError::Refused {
        reason: "denied for 24h".into(),
        not_member: false,
        denied_until_ms: 0,
    }));
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "refused");
    assert_eq!(st.reason, "join refused: denied for 24h");
    assert!(st.can_retry);
    assert_nothing_registered(&n);
}

/// Every listed machine that answers as not a member is left out, and the error names them.
#[tokio::test]
async fn members_that_are_not_members_are_skipped_and_named() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.join_outcome) = Some(Err(JoinError::Refused {
        reason: "not a member".into(),
        not_member: true,
        denied_until_ms: 0,
    }));
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "refused");
    assert_eq!(
        st.reason,
        "every listed machine that answered (studio) is not a member of the mesh; sign in on a current member so the a"
            .to_owned()
            + "ccount lists it, then sign in here again"
    );
}

/// A member that offers a mesh other than the account's is refused.
#[tokio::test]
async fn a_member_offering_another_mesh_is_refused() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.join_outcome) = Some(Ok(AccountOutcome {
        mesh_id: "mesh-x".into(),
        ..AccountOutcome::default()
    }));
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "refused");
    assert_eq!(
        st.reason,
        format!("member studio offered mesh mesh-x, but your account is registered with {TARGET}")
    );
}

/// TestDaemonAccountLoginAutoJoinUnlockedMesh (the check of the served records): records that do not found the
/// account's mesh or admit this node are refused, and nothing is adopted or registered.
#[tokio::test]
async fn served_records_that_do_not_make_this_node_a_member_are_refused() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.join_outcome) = Some(Ok(AccountOutcome {
        mesh_id: TARGET.into(),
        ..AccountOutcome::default()
    }));
    let before = n.acct.core.view().mesh_id.clone();
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "refused");
    assert!(st.reason.contains("founding record"), "{}", st.reason);
    assert_eq!(n.acct.core.view().mesh_id, before);
    assert_nothing_registered(&n);
}

/// TestDaemonAccountLoginOfflinePeerWaitsWithoutSplitBrainThenJoins and
/// TestDaemonAccountLoginLogoutCancelsBackgroundWorkerAndKeepsZeroRelay: no member online is an honest waiting
/// state retried in the background; a cancel (sign-out) ends the worker and clears the status.
#[tokio::test]
async fn an_offline_fleet_waits_and_a_cancel_ends_the_worker() {
    let dialer = Arc::new(PipeDialer::new());
    dialer.offline.store(true, Ordering::SeqCst);
    let n = node(Fake::new(), Some(dialer.clone()), |_| {});
    let mut tok = offered(vec![member(3, "studio")]);
    tok.assertion = None;
    let r = sign_in(&n, tok).await.unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "waiting_for_online_member");
    assert!(st.can_retry);
    assert_nothing_registered(&n);
    // The assertion here has no expiry, so the worker gives up at once with the expired status.
    tokio::time::timeout(Duration::from_secs(10), async {
        while n
            .acct
            .account_join_status()
            .is_some_and(|s| s.state != "expired")
        {
            // discipline-allow: test-fixed-sleep bounded poll of a condition (the outer timeout), never a sleep then read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let st = n.acct.account_join_status().unwrap();
    assert!(st.requires_sign_in);
    assert!(
        st.reason
            .starts_with("No machine came online before sign-in expired.")
    );
    n.acct.cancel_account_join();
    assert_eq!(n.acct.account_join_status(), None);
}

/// TestDaemonAccountLoginLockedMeshQueuesWatchesApprovesAndJoins (the queue and the QR refresh): a locked mesh
/// queues the request on the member; the status carries the QR fields and this machine's key hash; a QR refresh
/// rotates them while the request is pending; a cancel ends it.
#[tokio::test]
async fn a_locked_mesh_queues_the_request_and_the_qr_refreshes() {
    let dialer = Arc::new(PipeDialer {
        mesh_code: goat2_pen_proto::wire::close_code::NOT_ADMITTED,
        ..PipeDialer::new()
    });
    let n = node(Fake::new(), Some(dialer), |_| {});
    *lock(&n.fake.join_outcome) = Some(Ok(AccountOutcome {
        mesh_id: TARGET.into(),
        queued_id: "req-1".into(),
        queued_by: "studio".into(),
        qr_request_id: "qr-1".into(),
        qr_challenge: "chal-1".into(),
        qr_expires_at: 99,
        qr_approver_node_id: "node-a".into(),
        qr_verify_code: "123456".into(),
        ..AccountOutcome::default()
    }));
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "pending_approval");
    assert_eq!(
        (st.request_id.as_str(), st.queued_by.as_str()),
        ("req-1", "studio")
    );
    assert_eq!(st.qr_challenge, "chal-1");
    assert_eq!(
        st.qr_pub_key_hash,
        device_pub_key_hash(n.acct.id.sign_pub(), n.acct.id.noise_pub())
    );
    assert!(st.expires_at > n.acct.now_ms());
    assert_nothing_registered(&n);
    *lock(&n.fake.qr_outcome) = Some(Ok(AccountOutcome {
        qr_request_id: "qr-2".into(),
        qr_challenge: "chal-2".into(),
        qr_expires_at: 100,
        qr_approver_node_id: "node-a".into(),
        qr_verify_code: "654321".into(),
        ..AccountOutcome::default()
    }));
    let rotated = n.acct.account_join_qr_refresh().await.unwrap();
    assert_eq!(rotated.qr_challenge, "chal-2");
    assert_eq!(rotated.qr_verify_code, "654321");
    assert_eq!(rotated.request_id, "req-1");
    n.acct.cancel_account_join();
    let e = n.acct.account_join_qr_refresh().await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "no pending account join request to refresh QR for"
    );
}

/// Issue #4252: a node admitted by an earlier attempt syncs as a member; with no member to sync from it waits.
#[tokio::test]
async fn an_already_admitted_node_waits_to_sync_as_a_member() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.join_outcome) = Some(Err(JoinError::Refused {
        reason: "already a member".into(),
        not_member: false,
        denied_until_ms: 0,
    }));
    let r = sign_in(&n, offered(vec![member(3, "studio")]))
        .await
        .unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "waiting_for_online_member");
    assert_eq!(
        st.reason,
        "This machine is already a member of your fleet; waiting to sync from an online machine."
    );
    n.acct.cancel_account_join();
}

/// A sign-in to this node's own mesh binds it, and any stale join status is replaced by `bound`.
#[tokio::test]
async fn a_sign_in_to_this_mesh_binds_it() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.register_ent) = relay_jwt();
    let r = sign_in(&n, token("acct-1")).await.unwrap();
    let st = join_status(&r);
    assert_eq!(st.state, "bound");
    assert_eq!(st.member_count, 1);
    let b = lock(&n.fake.binds)[0].clone();
    assert_eq!(b.account_id, "acct-1");
    assert_eq!(b.provider, "google");
    let local = lock(&n.fake.local).clone().unwrap();
    assert_eq!(
        &local.entitlement_raw[..],
        relay_jwt().as_bytes(),
        "the register's token replaces the onboarding one"
    );
}

/// TestDaemonAccountLoginOfflinePeerWaitsWithoutSplitBrainThenJoins (the wait): while the assertion is live the worker
/// keeps retrying the offline fleet; a sign-out (`CancelAccountJoin`) ends it and nothing more is dialed.
#[tokio::test]
async fn the_waiting_worker_retries_until_cancelled() {
    let dialer = Arc::new(PipeDialer::new());
    dialer.offline.store(true, Ordering::SeqCst);
    let n = node(Fake::new(), Some(dialer.clone()), |_| {});
    let mut tok = offered(vec![member(3, "studio")]);
    tok.assertion = Some(goat2_pen_proto::login::Assertion {
        body: b"{}".to_vec(),
        sig: [0; 64],
        claims: goat2_pen_proto::login::AssertionBody {
            exp: n.acct.now_ms() / 1000 + 600,
            ..Default::default()
        },
    });
    let r = sign_in(&n, tok).await.unwrap();
    assert_eq!(join_status(&r).state, "waiting_for_online_member");
    let first = dialer.dials.load(Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(10), async {
        while dialer.dials.load(Ordering::SeqCst) < first + 3 {
            // discipline-allow: test-fixed-sleep bounded poll of the dial count (the outer timeout), never a sleep then read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the worker retries");
    n.acct.cancel_account_join();
    // discipline-allow: test-fixed-sleep lets a dial already under way at the cancel finish before the count is read
    tokio::time::sleep(Duration::from_millis(60)).await;
    let after = dialer.dials.load(Ordering::SeqCst);
    // discipline-allow: test-fixed-sleep the quiet window of a negative check: no dial may follow the cancel
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(
        dialer.dials.load(Ordering::SeqCst),
        after,
        "a cancelled worker dials no more"
    );
    assert_eq!(n.acct.account_join_status(), None);
    assert_nothing_registered(&n);
}

/// A sign-in's save that waits for `acct_save` while a sign-out cancels its flight writes nothing: the production
/// seams read the flight's cancellation under the lock (account.go:1100-1105), so a queued write cannot undo a logout.
#[tokio::test]
async fn a_cancel_while_the_save_waits_for_acct_save_refuses_the_write() {
    let n = node(Fake::new(), None, |_| {});
    let st = build_local_account_state(&token("acct-1"), "google", "https://login.test");
    for guarded in [false, true] {
        let ctx = Cancel::new();
        let save = n.acct.acct_save();
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn({
            let (acct, ctx, st) = (Arc::clone(&n.acct), ctx.clone(), st.clone());
            move || {
                tx.send(()).unwrap();
                if guarded {
                    Lanes.set_local_account_state_guarded(&acct, &ctx, &st, &|| Ok(()))
                } else {
                    Lanes.set_local_account_state(&acct, &ctx, &st)
                }
            }
        });
        rx.recv().unwrap();
        // The writer is past its call and blocked on acct_save (a write that had not started yet would see the
        // cancel either way, so this wait only makes the regression visible).
        // discipline-allow: test-fixed-sleep puts the writer on acct_save before the cancel; the write is refused either way (see the comment above)
        std::thread::sleep(Duration::from_millis(50));
        ctx.cancel();
        drop(save);
        let r = t.join().unwrap();
        assert!(
            matches!(r, Err(LoginErr::Forgotten)),
            "guarded={guarded}: {r:?}"
        );
        assert_eq!(Lanes.local_account(&n.acct), None, "guarded={guarded}");
    }
}

/// The account join's barrier drains the account admissions under way (account_join.go:806, outgoing.go:16-33): it
/// waits while one runs, ends once none does, and its flight's cancel ends the wait with `context canceled`.
#[tokio::test]
async fn the_join_barrier_drains_account_admissions_and_its_cancel_ends_the_wait() {
    let n = node(Fake::new(), None, |_| {});
    let admissions = &n.acct.shared().admissions;
    admissions.store(1, Ordering::SeqCst);
    let ctx = Cancel::new();
    let wait = n.acct.drain_account_admissions(Some(&ctx));
    tokio::pin!(wait);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut wait)
            .await
            .is_err(),
        "an admission under way holds the join"
    );
    admissions.store(0, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the drain ends once no admission runs")
        .unwrap();

    admissions.store(1, Ordering::SeqCst);
    let ctx = Cancel::new();
    let started = std::time::Instant::now();
    let wait = n.acct.drain_account_admissions(Some(&ctx));
    ctx.cancel();
    assert!(wait.await.is_err(), "the flight's cancel ends the wait");
    assert!(started.elapsed() < Duration::from_secs(2));
    admissions.store(0, Ordering::SeqCst);
}

/// The drain contract P2-B's invite join relies on (the lane devlog's hand-off), through the handle another lane keeps:
/// it returns at once when nothing is under way, waits while any admission counts itself and ends once none does,
/// and ends with `DrainCanceled` on the join's cancel or on the daemon's stop.
#[tokio::test]
async fn the_admission_drain_handle_keeps_the_drain_contract() {
    use crate::account::DrainCanceled;
    let n = node(Fake::new(), None, |_| {});
    let drain = n.acct.admission_drain();
    let admissions = &n.acct.shared().admissions;
    tokio::time::timeout(Duration::from_secs(10), drain(None))
        .await
        .expect("nothing under way: no wait")
        .unwrap();

    admissions.store(2, Ordering::SeqCst);
    let wait = drain(Some(Cancel::new()));
    tokio::pin!(wait);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut wait)
            .await
            .is_err(),
        "two admissions under way hold the join"
    );
    admissions.fetch_sub(1, Ordering::SeqCst);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut wait)
            .await
            .is_err(),
        "one admission still under way holds the join"
    );
    admissions.fetch_sub(1, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the drain ends once no admission runs")
        .unwrap();

    admissions.store(1, Ordering::SeqCst);
    let cancel = Cancel::new();
    let wait = drain(Some(cancel.clone()));
    cancel.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), wait)
            .await
            .expect("the cancel ends the wait"),
        Err(DrainCanceled)
    );

    let wait = drain(None);
    tokio::pin!(wait);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut wait)
            .await
            .is_err(),
        "with no cancel the drain waits for the admission"
    );
    n.acct.core().stop(crate::runtime::StopReason::Stopped);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), wait)
            .await
            .expect("the daemon's stop ends the wait"),
        Err(DrainCanceled)
    );
    admissions.store(0, Ordering::SeqCst);
}

/// A dialer whose account session opens on an in-memory pipe whose far end the test holds.
struct HeldPeer(Mutex<Option<goat2_pen_net::conn::BoxConn>>);

impl AccountDialer for HeldPeer {
    fn open_account<'a>(
        &'a self,
        _c: DialCtx,
        _id: &'a Arc<PenIdentity>,
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _name: &'a str,
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<MeshLink, SessionError>> {
        Box::pin(async move {
            let (a, b) = goat2_pen_net::conn::pipe();
            *lock(&self.0) = Some(b);
            Ok(a as MeshLink)
        })
    }
    fn open_mesh<'a>(
        &'a self,
        _c: DialCtx,
        _id: &'a Arc<PenIdentity>,
        _d: &'a [String],
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<(MeshLink, String), (SessionError, String)>> {
        Box::pin(async { Err((SessionError::closed(close_code::OFFLINE), String::new())) })
    }
}

/// A cancel during the exchange after the dial (the member read the assertion and never answers) ends the account
/// join at once with Go's `context canceled`, and the link is closed (account.go:522-523, mesh/account.go:347).
#[tokio::test]
async fn a_cancel_mid_exchange_ends_the_account_join_promptly() {
    let dir = tempfile::tempdir().unwrap();
    let home = goat2_pen_store::Home::open_dir_with(
        goat2_pen_proto::wire::ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let id = Arc::new(home.ensure_identity().unwrap().0);
    let dialer = HeldPeer(Mutex::new(None));
    let jc = JoinCtx::new(
        goat2_pen_proto::wire::ChannelTag::Release,
        PqMode::Prefer,
        &id,
        &dialer,
    );
    let cancel = Cancel::new();
    let r = Reach::new(vec!["wss://relay.test".into()], None, cancel.clone(), None);
    let assertion = goat2_pen_proto::login::Assertion {
        body: b"{}".to_vec(),
        sig: [0; 64],
        claims: goat2_pen_proto::login::AssertionBody::default(),
    };
    let members = [member(3, "studio")];
    let join = jc.account_join(&r, "node-b", Some(&assertion), &members);
    tokio::pin!(join);
    // The member's side: wait (bounded) until the joiner's first line arrived, then cancel.
    let peer = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                _ = &mut join => panic!("the join ended before its cancel"),
                // discipline-allow: test-fixed-sleep bounded poll of the held peer (the outer timeout), never a sleep then read
                () = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
            if let Some(p) = lock(&dialer.0).clone() {
                break p;
            }
        }
    })
    .await
    .expect("the joiner dialed");
    let first = tokio::select! {
        _ = &mut join => panic!("the join ended before its cancel"),
        m = tokio::time::timeout(Duration::from_secs(10), peer.recv()) => m,
    };
    assert!(first.expect("the joiner sent its assertion").is_ok());
    let started = std::time::Instant::now();
    cancel.cancel();
    let (out, _) = tokio::time::timeout(Duration::from_secs(5), join)
        .await
        .expect("the cancel ends the join");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    match out {
        Err(e @ JoinFail::Canceled) => assert_eq!(e.to_string(), "context canceled"),
        other => panic!("{other:?}"),
    }
    assert!(
        tokio::time::timeout(Duration::from_secs(5), peer.recv())
            .await
            .expect("the link is closed")
            .is_err()
    );
}
