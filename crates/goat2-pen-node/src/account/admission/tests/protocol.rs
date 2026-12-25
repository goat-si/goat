//! ServeAccount against AccountJoin over an in-memory link pair, with real signed records, cards and assertions:
//! admit (unlocked), queue (locked), refusals (denied, revoked, wrong binding, wrong session key, unbound mesh, not a
//! member), the 4408 of a silent joiner, the QR refresh, a check, and the four account session slots (4429).

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::conn::{Link, close_code};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::VIA_GOOGLE;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_proto::wire::ChannelTag;
use tokio::time::Instant;

use super::super::desk::Slots;
use super::super::join::{
    AccountOutcome, account_join, check_pending, go_os, refresh_account_qr, same_key,
};
use super::super::pending::{DENIED, DenySubject, PendingStatus};
use super::super::protocol::{AccountResult, serve_account};
use super::super::store::{AccountStore as _, Lines};
use super::fixture::*;
use crate::membership::{JoinError, NOT_MEMBER_REASON, SessionError};

const DEADLINE: Duration = Duration::from_secs(10);

/// One account join of `joiner` with `assertion` against the fixture's member.
async fn join(
    fx: &Fx,
    joiner: &PenIdentity,
    assertion: &Value,
) -> (
    Result<AccountResult, SessionError>,
    Result<AccountOutcome, JoinError>,
) {
    let (m, j) = link_pair();
    let deadline = Instant::now() + DEADLINE;
    let a = fx
        .acct
        .admission_for(None, "wss://relay.example:443", joiner.noise_pub_b64());
    tokio::join!(
        serve_account(&m, joiner.noise_pub(), &a, deadline),
        account_join(
            &j,
            joiner,
            ChannelTag::Release,
            "node-b",
            assertion,
            deadline
        ),
    )
}

fn refused(r: &Result<AccountOutcome, JoinError>) -> (String, bool) {
    match r {
        Err(JoinError::Refused {
            reason, not_member, ..
        }) => (reason.clone(), *not_member),
        other => panic!("want a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn an_unlocked_bound_mesh_admits_via_google_and_sends_its_set() {
    let fx = Fx::new(Setup::default());
    let b = ident(2);
    let (served, joined) = join(&fx, &b, &assertion(&ident(9), &b, SUB, T0)).await;
    let served = served.unwrap();
    let joined = joined.unwrap();
    let m = served.admitted.expect("admitted");
    assert_eq!(
        (m.name.as_str(), m.via.as_str(), m.email.as_str()),
        ("node-b", VIA_GOOGLE, EMAIL)
    );
    assert_eq!(m.node_id, b.node_id());
    assert_eq!(joined.mesh_id, fx.store.mesh_id());
    assert_eq!(joined.records.len(), fx.set().len());
    assert!(joined.queued_id.is_empty());
    assert!(fx.store.view().members.contains_key(&b.sign_pub_b64()));
    // the admit names the assertion's hash
    let admit = fx.set().records().into_iter().find(|r| {
        r.b.card
            .as_ref()
            .is_some_and(|c| c.c.sign_pub == b.sign_pub_b64())
    });
    assert!(
        admit
            .unwrap()
            .b
            .assertion
            .as_deref()
            .is_some_and(|h| !h.is_empty())
    );
    // a second join of the same machine: already a member
    let (_, again) = join(&fx, &b, &assertion(&ident(9), &b, SUB, T0)).await;
    assert_eq!(refused(&again).0, "already a member");
}

/// Apple shares no email when the person hides it, so the assertion's is empty. The account still joins its own mesh, at
/// once or after an approval. Views show no email, and the record's has the 1 to 254 bytes older nodes ask for.
#[tokio::test]
async fn an_account_without_an_email_joins_at_once_and_after_an_approval() {
    for unlocked in [true, false] {
        let fx = Fx::new(Setup {
            unlocked,
            ..Setup::default()
        });
        let b = ident(2);
        let (served, joined) = join(&fx, &b, &assertion_of(&ident(9), &b, SUB, "", T0)).await;
        served.unwrap();
        let queued = joined.unwrap().queued_id;
        assert_eq!(queued.is_empty(), unlocked);
        if !unlocked {
            fx.acct.approve(&b.fingerprint()).await.unwrap();
        }
        let m = fx.store.view().members[&b.sign_pub_b64()].clone();
        assert_eq!((m.via.as_str(), m.email.as_str()), (VIA_GOOGLE, ""));
        let signed = fx
            .set()
            .records()
            .into_iter()
            .find_map(|r| r.b.email.clone());
        assert!(signed.is_some_and(|e| (1..=254).contains(&e.len())));
    }
}

#[tokio::test]
async fn a_locked_mesh_queues_the_request_with_a_qr_challenge() {
    let fx = Fx::new(Setup {
        unlocked: false,
        ..Setup::default()
    });
    let b = ident(3);
    let (served, joined) = join(&fx, &b, &assertion(&ident(9), &b, SUB, T0)).await;
    let joined = joined.unwrap();
    let fp = b.fingerprint();
    assert_eq!(served.unwrap().queued_id, fp[..9]);
    assert_eq!(joined.queued_id, fp[..9]);
    assert_eq!(joined.queued_by, "node-a");
    assert!(joined.records.is_empty());
    assert_eq!(joined.qr_expires_at, T0 + 90_000);
    assert_eq!(joined.qr_approver_node_id, ident(1).node_id());
    assert_eq!(joined.qr_challenge.len(), 22);
    assert_eq!(joined.qr_request_id.len(), 22);
    let code = joined.qr_verify_code.as_bytes();
    assert!(
        code.len() == 7
            && code[3] == b' '
            && code
                .iter()
                .enumerate()
                .all(|(i, c)| i == 3 || c.is_ascii_digit())
    );
    let p = fx.acct.admission.pending.all(fx.now());
    assert_eq!(p.len(), 1);
    let p = &p[0];
    assert_eq!(
        (p.sub.as_str(), p.issuer.as_str(), p.email.as_str()),
        (SUB, LOGIN, EMAIL)
    );
    assert_eq!(
        p.kid,
        goat2_pen_proto::login::login_kid(ident(9).sign_pub())
    );
    assert_eq!(p.device_os, go_os());
    // the relay URL as Go's sanitizeIPRegion reads it: no port to split off, so it stays
    assert_eq!(p.observed_remote_addr, "wss://relay.example:443");
    assert_eq!(p.host_fingerprint, fp);
    assert_eq!(p.verify_code, joined.qr_verify_code);
    assert!(fx.logged(&format!("approve with: goat2-pen approve '{fp}'")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        use goat2_pen_store::pending::PENDING_FILE;
        let mode = std::fs::metadata(fx.home.path(PENDING_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(!fx.store.view().members.contains_key(&b.sign_pub_b64()));

    // the queued machine rotates its challenge over a new session
    let (m, j) = link_pair();
    let deadline = Instant::now() + DEADLINE;
    let a = fx.acct.admission_for(None, "", b.noise_pub_b64());
    let (served, out) = tokio::join!(
        serve_account(&m, b.noise_pub(), &a, deadline),
        refresh_account_qr(&j, deadline)
    );
    let out = out.unwrap();
    assert_eq!(served.unwrap().queued_id, fp[..9]);
    assert_eq!(
        (out.queued_id.as_str(), out.queued_by.as_str()),
        (&fp[..9], "node-a")
    );
    assert_ne!(out.qr_challenge, joined.qr_challenge);
    assert_ne!(out.qr_request_id, joined.qr_request_id);
    let p = fx.acct.admission.pending.all(fx.now()).remove(0);
    assert_eq!(
        (p.qr_challenge.clone(), p.request_id.clone()),
        (out.qr_challenge, out.qr_request_id)
    );

    // a machine nobody queued has nothing to refresh
    let c = ident(4);
    let (m, j) = link_pair();
    let a = fx.acct.admission_for(None, "", c.noise_pub_b64());
    let (_, out) = tokio::join!(
        serve_account(&m, c.noise_pub(), &a, deadline),
        refresh_account_qr(&j, deadline)
    );
    assert_eq!(refused(&out).0, "no pending join request for this device");
}

#[tokio::test]
async fn refusals_name_their_reason() {
    let fx = Fx::new(Setup::default());
    let login = ident(9);
    // another Google account
    let b = ident(2);
    let (_, r) = join(&fx, &b, &assertion(&login, &b, "2002", T0)).await;
    assert_eq!(refused(&r).0, "login: assertion for another Google account");
    // another login key
    let (_, r) = join(&fx, &b, &assertion(&ident(7), &b, SUB, T0)).await;
    assert_eq!(
        refused(&r).0,
        "login: assertion is not signed by this login key"
    );
    // an assertion for another machine's keys
    let (_, r) = join(&fx, &b, &assertion(&login, &ident(5), SUB, T0)).await;
    assert_eq!(refused(&r).0, "the assertion is not for this session's key");
    // expired, and from the future
    let (_, r) = join(&fx, &b, &assertion(&login, &b, SUB, T0 - 661_000)).await;
    assert!(
        refused(&r)
            .0
            .starts_with("clock skew or an expired sign-in")
    );
    let (_, r) = join(&fx, &b, &assertion(&login, &b, SUB, T0 + 61_000)).await;
    assert!(
        refused(&r)
            .0
            .starts_with("clock skew: the assertion was issued in the future")
    );
    // malformed
    let junk =
        goat2_pen_proto::strictjson::parse(b"{\"body\":\"x\",\"sig\":\"y\",\"z\":1}").unwrap();
    let (_, r) = join(&fx, &b, &junk).await;
    assert_eq!(refused(&r).0, "malformed assertion");
    // denied
    fx.acct
        .admission
        .pending
        .deny_key(&b.sign_pub_b64(), DenySubject::default(), fx.now())
        .unwrap();
    let (_, r) = join(&fx, &b, &assertion(&login, &b, SUB, T0)).await;
    assert_eq!(refused(&r).0, DENIED);
    let until = |r: &Result<AccountOutcome, JoinError>| match r {
        Err(JoinError::Refused {
            denied_until_ms, ..
        }) => *denied_until_ms,
        other => panic!("want a refusal, got {other:?}"),
    };
    assert_eq!(until(&r), fx.now() + 15 * 60 * 1000);
    // a copied assertion on another machine's session learns the refusal and nothing about its end
    let (_, r) = join(&fx, &ident(4), &assertion(&login, &b, SUB, T0)).await;
    assert_eq!((refused(&r).0.as_str(), until(&r)), (DENIED, 0));
    // revoked
    let c = ident(3);
    let (s, _) = join(&fx, &c, &assertion(&login, &c, SUB, T0)).await;
    assert!(s.unwrap().admitted.is_some());
    fx.revoke(&c.sign_pub_b64());
    let (_, r) = join(&fx, &c, &assertion(&login, &c, SUB, T0)).await;
    assert_eq!(refused(&r).0, "this key was revoked");
    // a member that is itself revoked admits nobody
    let fx2 = Fx::new(Setup::default());
    fx2.revoke(&ident(1).sign_pub_b64());
    let d = ident(6);
    let (_, r) = join(&fx2, &d, &assertion(&login, &d, SUB, T0)).await;
    assert_eq!(refused(&r), (NOT_MEMBER_REASON.to_owned(), true));
}

/// One `check-pending` of `joiner` against the fixture's member.
async fn ask(fx: &Fx, joiner: &PenIdentity) -> Result<PendingStatus, JoinError> {
    let (m, j) = link_pair();
    let deadline = Instant::now() + DEADLINE;
    let a = fx.acct.admission_for(None, "", joiner.noise_pub_b64());
    let (_, answer) = tokio::join!(
        serve_account(&m, joiner.noise_pub(), &a, deadline),
        check_pending(&j, deadline)
    );
    answer
}

#[tokio::test]
async fn a_waiting_machine_asks_what_became_of_its_request() {
    let fx = Fx::new(Setup {
        unlocked: false,
        ..Setup::default()
    });
    let b = ident(3);
    let none = "no pending join request for this device";
    let refusal = |r: Result<PendingStatus, JoinError>| match r {
        Err(JoinError::Refused { reason, .. }) => reason,
        other => panic!("want a refusal, got {other:?}"),
    };
    assert_eq!(refusal(ask(&fx, &b).await), none);
    join(&fx, &b, &assertion(&ident(9), &b, SUB, T0))
        .await
        .1
        .unwrap();
    assert_eq!(
        ask(&fx, &b).await.unwrap(),
        PendingStatus::Queued { qr_stale: false }
    );
    // another machine learns nothing of it
    assert_eq!(refusal(ask(&fx, &ident(4)).await), none);
    fx.acct.deny(&b.fingerprint()).unwrap();
    assert_eq!(
        ask(&fx, &b).await.unwrap(),
        PendingStatus::Denied {
            until_ms: fx.now() + 15 * 60 * 1000
        }
    );
    // a machine that is no member answers nothing
    fx.revoke(&ident(1).sign_pub_b64());
    assert_eq!(refusal(ask(&fx, &b).await), NOT_MEMBER_REASON);
}

#[tokio::test]
async fn an_unbound_mesh_refuses_account_joins() {
    let fx = Fx::new(Setup {
        bound: false,
        ..Setup::default()
    });
    let b = ident(2);
    let (served, r) = join(&fx, &b, &assertion(&ident(9), &b, SUB, T0)).await;
    assert_eq!(refused(&r).0, "this mesh is not bound to a Google account");
    assert_eq!(
        served.unwrap_err().msg,
        "join refused: this mesh is not bound to a Google account"
    );
}

#[tokio::test]
async fn a_joiner_that_sends_nothing_is_closed_4408() {
    let opts = super::super::Options {
        account_wait: Duration::from_millis(50),
        ..super::super::Options::default()
    };
    let fx = Fx::new(Setup {
        opts,
        ..Setup::default()
    });
    let (m, j) = link_pair();
    let b = ident(2);
    let a = fx.acct.admission_for(None, "", b.noise_pub_b64());
    let res = serve_account(&m, b.noise_pub(), &a, Instant::now() + DEADLINE).await;
    assert_eq!(res.unwrap_err().code, close_code::TIMEOUT);
    assert_eq!(j.recv().await.unwrap_err().code(), close_code::TIMEOUT);
    // the session's own deadline passing first is its context error, no 4408
    let (m, _j) = link_pair();
    let res = serve_account(
        &m,
        b.noise_pub(),
        &a,
        Instant::now() + Duration::from_millis(20),
    )
    .await;
    assert_eq!(res.unwrap_err().msg, "context deadline exceeded");
}

/// A joiner's `check` (`CheckWith`: the check line, then a sync as on kind 0x01) with the records `held`.
async fn check(
    fx: &Fx,
    b: &PenIdentity,
    held: Vec<goat2_pen_proto::mesh::record::Record>,
) -> (
    Result<AccountResult, SessionError>,
    Result<Vec<Msg>, SessionError>,
) {
    let (m, j) = link_pair();
    let deadline = Instant::now() + DEADLINE;
    let a = fx.acct.admission_for(None, "", b.noise_pub_b64());
    let raw = assertion(&ident(9), b, SUB, T0);
    let joiner = async {
        let mut c = Lines::new(&j, deadline);
        c.write(&Msg {
            t: "check".into(),
            assertion: Some(raw.clone()),
            ..Msg::default()
        })
        .await?;
        c.write(&Msg {
            t: "hello".into(),
            pen: "1.1".into(),
            have: Some(Vec::new()),
            ..Msg::default()
        })
        .await?;
        c.write_records(&held).await?;
        c.write(&Msg {
            t: "done".into(),
            ..Msg::default()
        })
        .await?;
        let mut got = Vec::new();
        loop {
            let m = c.read().await?;
            let end = m.t == "done" || m.t == "refused";
            got.push(m);
            if end {
                return Ok(got);
            }
        }
    };
    tokio::join!(serve_account(&m, b.noise_pub(), &a, deadline), joiner)
}

#[tokio::test]
async fn a_check_answers_records_only_to_a_machine_its_records_admit() {
    let fx = Fx::new(Setup::default());
    let b = ident(2);
    // nothing held that admits it
    let (served, got) = check(&fx, &b, Vec::new()).await;
    assert!(served.is_err());
    let got = got.unwrap();
    assert_eq!(got[0].t, "hello");
    assert_eq!(
        got.last().unwrap().reason,
        "with the records it holds this machine is still not a member here"
    );
    // an admit by this member that this member has not stored yet (signed on a copy)
    let mut copy = fx.set();
    let card = goat2_pen_proto::mesh::record::Card::make(
        &b,
        ChannelTag::Release,
        &copy.mesh_id.clone(),
        &ident(1).node_id(),
        &"A".repeat(22),
        "node-b",
    )
    .unwrap();
    copy.append(
        &ident(1),
        goat2_pen_proto::mesh::record::TYPE_ADMIT,
        T0,
        &goat2_pen_proto::mesh::record::RecordFields {
            card: Some(card),
            ..Default::default()
        },
    )
    .unwrap();
    let (served, got) = check(&fx, &b, copy.records()).await;
    assert_eq!(served.unwrap(), AccountResult::default());
    let got = got.unwrap();
    assert_eq!(got.last().unwrap().t, "done");
    let sent: usize = got
        .iter()
        .map(|m| m.records.as_ref().map_or(0, Vec::len))
        .sum();
    assert_eq!(sent, fx.set().len());
    // nothing the joiner sent was stored
    assert!(!fx.store.view().members.contains_key(&b.sign_pub_b64()));
}

#[tokio::test]
async fn a_fifth_account_session_evicts_the_oldest_unasserted_one_4429() {
    let slots = Arc::new(Slots::default());
    let mut held = Vec::new();
    for _ in 0..4 {
        let (m, j) = link_pair();
        held.push((slots.reserve(&m).unwrap(), m, j));
    }
    // the first asserted: the second is the oldest evictable
    held[0]
        .0
        .asserted
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (m5, _j5) = link_pair();
    let fifth = slots.reserve(&m5).unwrap();
    assert_eq!(held[1].2.recv().await.unwrap_err().code(), close_code::CAPS);
    assert_eq!(slots.taken(), 4);
    // every slot asserted: a sixth is refused
    for (s, _, _) in &held {
        s.asserted.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    fifth
        .asserted
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (m6, _j6) = link_pair();
    assert!(slots.reserve(&m6).is_none());
    slots.release(&fifth);
    assert!(slots.reserve(&m6).is_some());
}

#[test]
fn same_key_reads_lenient_base64url() {
    let b = ident(2);
    assert!(same_key(&b.sign_pub_b64(), b.sign_pub()));
    assert!(!same_key(&b.sign_pub_b64(), b.noise_pub()));
    assert!(!same_key("short", b.sign_pub()));
}

/// `closeAllAccountSessions` (account.go:2351-2361) closes inline: once it returns, every session it counted is
/// closed 4401 (the deletion reports them closed only after that), and the slots are empty.
#[tokio::test(flavor = "current_thread")]
async fn closing_every_account_session_completes_before_it_returns() {
    use futures_util::FutureExt as _;
    let slots = Arc::new(Slots::default());
    let mut held = Vec::new();
    for _ in 0..3 {
        let (m, j) = link_pair();
        held.push((slots.reserve(&m).unwrap(), m, j));
    }
    assert_eq!(slots.close_all().await, 3);
    assert_eq!(slots.taken(), 0);
    for (_, _, j) in &held {
        let got = j
            .recv()
            .now_or_never()
            .expect("already closed, with no task left to run");
        assert_eq!(got.unwrap_err().code(), close_code::NOT_ADMITTED);
    }
}
