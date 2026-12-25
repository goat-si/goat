//! Account recovery on a new computer (issue #7089): what ends a join and what keeps it waiting, the question a waiting
//! machine asks, the sign-in kept for an invite, the refusals before a fleet reset, and the notice of a displaced machine.
//! The two daemons' whole flows are compared with Go's in `goat2-pen-cli/tests/g2b_recovery.rs`.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::identity::{PenIdentity, node_id};
use goat2_pen_proto::login::{Assertion, AssertionBody, login_kid};
use goat2_pen_proto::mesh::{b64, record};
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::wire::{ChannelTag, close_code};
use goat2_pen_store::mesh_file::MeshFile;

use super::dial::{AccountDialer, DialCtx};
use super::fleet_reset::FleetResetRequest;
use super::flights::{Flights, login_start_key};
use super::race::{JoinCtx, JoinFail, Reach};
use super::seams::LoginErr;
use super::status::AccountMeshJoinStatus;
use super::testkit::{
    Fake, Node, PipeDialer, bindable_node, bindable_node_with, lock, node, token,
};
use super::verdict::*;
use crate::account::admission::{AccountOutcome, PendingStatus};
use crate::account::client::{
    Capabilities, ClientError, DisplacedError, INTENT_FLEET_RESET, Key, OfferedMember, OfferedMesh,
    Sentinel, Start, Token, unmarshal_token_for_tests,
};
use crate::membership::{JoinError, MeshLink, SessionError};

const TARGET: &str = "mesh-of-the-account";
const NOW: i64 = 1_800_000_000_000;

fn member(seed: u8, kind: &str) -> OfferedMember {
    let sign = [seed; 32];
    OfferedMember {
        node_id: node_id(&sign),
        sign_pub: b64::encode(&sign),
        noise_pub: b64::encode(&[seed.wrapping_add(1); 32]),
        name: format!("m{seed}"),
        device_kind: kind.into(),
    }
}

/// A token whose assertion lives ten more minutes of the node's clock.
fn live(n: &Node, members: Vec<OfferedMember>) -> Token {
    Token {
        assertion: Some(Assertion {
            body: Vec::new(),
            sig: [0; 64],
            claims: AssertionBody {
                exp: n.acct.now_ms() / 1000 + 600,
                account_id: "acct-1".into(),
                ..AssertionBody::default()
            },
        }),
        mesh: Some(OfferedMesh {
            mesh_id: TARGET.into(),
            members: Some(members),
        }),
        capabilities: Capabilities { fleet_reset: true },
        login_key: Key {
            kid: login_kid(&[7; 32]),
            public: b64::encode(&[7; 32]),
        },
        ..token("acct-1")
    }
}

async fn start(n: &Node, tok: Token, intent: &str) -> Start {
    n.fake.answer(Ok(tok));
    let ctx = n.acct.joiner.run.clone();
    let s = n
        .acct
        .account_login_for(&ctx, "google", "", intent, false)
        .await
        .unwrap();
    assert_eq!(
        s.intent,
        if intent == INTENT_FLEET_RESET {
            intent
        } else {
            ""
        }
    );
    Start {
        device_code: s.device_code,
        expires_in: 600,
        ..Start::default()
    }
}

async fn sign_in(n: &Node, tok: Token) -> AccountMeshJoinStatus {
    let st = start(n, tok, "").await;
    let ctx = n.acct.joiner.run.clone();
    let done = n
        .acct
        .account_login_complete_device_with_options(&ctx, "google", "", st, false);
    let r = tokio::time::timeout(Duration::from_secs(10), done)
        .await
        .expect("the sign-in ended")
        .unwrap();
    let st = r.mesh_join.expect("a join status");
    assert_eq!(n.acct.account_join_status().as_ref(), Some(&st));
    st
}

async fn wait_state(n: &Node, state: &str) -> AccountMeshJoinStatus {
    let poll = async {
        loop {
            if let Some(s) = n.acct.account_join_status()
                && s.state == state
            {
                return s;
            }
            // discipline-allow: test-fixed-sleep bounded poll of a condition (the outer timeout), never a sleep then read
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), poll)
        .await
        .unwrap_or_else(|_| panic!("never {state}: {:?}", n.acct.account_join_status()))
}

fn refused(reason: &str, denied_until_ms: i64) -> JoinError {
    JoinError::Refused {
        reason: reason.into(),
        not_member: false,
        denied_until_ms,
    }
}

fn queued() -> AccountOutcome {
    AccountOutcome {
        mesh_id: TARGET.into(),
        queued_id: "req-1".into(),
        queued_by: "studio".into(),
        qr_challenge: "chal-1".into(),
        ..AccountOutcome::default()
    }
}

/// The table of Go's TestJudgeJoin...: only an explained refusal or a result that cannot change ends a join.
#[test]
fn only_an_explained_refusal_ends_a_join() {
    let r = |reason: &str| JoinFail::Refused {
        reason: reason.into(),
        not_member: false,
        denied_until_ms: 0,
    };
    let code = |code| Verdict::Refused {
        code,
        denied_until_ms: 0,
    };
    let session = |c| JoinFail::Session(SessionError::closed(c));
    let cases = [
        (session(close_code::TIMEOUT), Verdict::Again),
        (session(close_code::NOT_ADMITTED), Verdict::Again),
        (session(close_code::CRYPTO), Verdict::Again),
        (JoinFail::Other("unexpected EOF".into()), Verdict::Again),
        (JoinFail::NoMemberOnline, Verdict::Again),
        (JoinFail::DeadlineExceeded, Verdict::Again),
        (r("qr_rate_limited: too many"), Verdict::Again),
        (r("already a member"), Verdict::AlreadyMember),
        (
            JoinFail::Mismatch("expected an offer".into()),
            code(REFUSAL_OTHER),
        ),
        (
            r("a member denied this machine; it may ask again after 24 hours"),
            code(REFUSAL_DENIED),
        ),
        (r("this key was revoked"), code(REFUSAL_REVOKED)),
        (
            r("account deletion is in progress"),
            code(REFUSAL_ACCOUNT_DELETING),
        ),
        (
            r("this mesh is not bound to a Google account"),
            code(REFUSAL_BINDING_MISMATCH),
        ),
        (
            r("login: assertion for another account"),
            code(REFUSAL_BINDING_MISMATCH),
        ),
        (r("something new"), code(REFUSAL_OTHER)),
    ];
    for (e, want) in cases {
        assert_eq!(judge_join(&e, NOW), want, "{e}");
    }
    // a member's word on the end of a denial is kept within the longest one there is
    let day = 24 * 60 * 60 * 1000;
    for (until, want) in [(NOW, 0), (NOW + 1, NOW + 1), (NOW + 2 * day, NOW + day)] {
        assert_eq!(clamp_denied_until(until, NOW), want);
    }
}

/// A member that goes away without a word (4408, EOF, or 4401 with no refusal) keeps the machine waiting; its answer later
/// still counts.
#[tokio::test]
async fn a_member_that_goes_away_keeps_the_join_waiting() {
    for code in [close_code::TIMEOUT, close_code::NOT_ADMITTED, 1] {
        let dialer = Arc::new(PipeDialer::new());
        dialer.account_code.store(code, Ordering::SeqCst);
        let n = node(Fake::new(), Some(dialer.clone()), |_| {});
        *lock(&n.fake.join_outcome) = Some(Ok(queued()));
        let st = sign_in(&n, live(&n, vec![member(3, "host"), member(5, "phone")])).await;
        assert_eq!(st.state, "waiting_for_online_member", "{code}");
        assert!(st.refusal_code.is_empty() && st.can_retry);
        assert_eq!(
            (st.listed_host_count, st.fleet_reset_supported),
            (Some(1), true)
        );
        dialer.account_code.store(0, Ordering::SeqCst);
        wait_state(&n, "pending_approval").await;
        n.acct.cancel_account_join();
    }
}

/// An account that lists phones only has no machine to ask: nothing is dialed.
#[tokio::test]
async fn phones_are_never_dialed() {
    let dialer = Arc::new(PipeDialer::new());
    let n = node(Fake::new(), Some(dialer.clone()), |_| {});
    let me = OfferedMember {
        node_id: n.acct.id.node_id(),
        ..member(9, "host")
    };
    let st = sign_in(&n, live(&n, vec![member(3, "phone"), me])).await;
    assert_eq!(st.state, "waiting_for_online_member");
    assert_eq!(st.listed_host_count, Some(0));
    assert!(st.requires_sign_in);
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_denial_carries_its_code_and_end() {
    let n = node(Fake::new(), None, |_| {});
    let until = n.acct.now_ms() + 60_000;
    let reason = "a member denied this machine; it may ask again later";
    *lock(&n.fake.join_outcome) = Some(Err(refused(reason, until)));
    let st = sign_in(&n, live(&n, vec![member(3, "")])).await;
    assert_eq!(
        (st.state.as_str(), st.refusal_code.as_str()),
        ("refused", REFUSAL_DENIED)
    );
    assert_eq!(st.denied_until_ms, until);
}

/// A queued machine asks what became of its request: a denial ends the wait at once, a burned challenge is replaced, and a
/// member that does not know the question is asked only once.
#[tokio::test]
async fn a_queued_machine_asks_what_became_of_its_request() {
    let waiting = || {
        let dialer = Arc::new(PipeDialer {
            mesh_code: close_code::NOT_ADMITTED,
            ..PipeDialer::new()
        });
        let n = node(Fake::new(), Some(dialer), |o| {
            o.account_check_pending = Duration::from_millis(10)
        });
        *lock(&n.fake.join_outcome) = Some(Ok(queued()));
        n
    };
    let n = waiting();
    *lock(&n.fake.pending_status) = Some(Err(refused("expected an assertion", 0)));
    sign_in(&n, live(&n, vec![member(3, "")])).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while n.fake.pending_asks.load(Ordering::SeqCst) == 0 {
            // discipline-allow: test-fixed-sleep bounded poll of a condition (the outer timeout), never a sleep then read
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // discipline-allow: test-fixed-sleep proves that nothing happens in ten more intervals
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(n.fake.pending_asks.load(Ordering::SeqCst), 1);
    assert_eq!(
        wait_state(&n, "pending_approval").await.qr_challenge,
        "chal-1"
    );
    n.acct.cancel_account_join();

    let n = waiting();
    *lock(&n.fake.qr_outcome) = Some(Ok(AccountOutcome {
        qr_challenge: "chal-2".into(),
        ..AccountOutcome::default()
    }));
    *lock(&n.fake.pending_status) = Some(Ok(PendingStatus::Queued { qr_stale: true }));
    sign_in(&n, live(&n, vec![member(3, "")])).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while wait_state(&n, "pending_approval").await.qr_challenge != "chal-2" {
            // discipline-allow: test-fixed-sleep bounded poll of a condition (the outer timeout), never a sleep then read
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the burned challenge was replaced");
    let until_ms = n.acct.now_ms() + 60_000;
    *lock(&n.fake.pending_status) = Some(Ok(PendingStatus::Denied { until_ms }));
    let st = wait_state(&n, "refused").await;
    assert_eq!(
        (st.refusal_code.as_str(), st.denied_until_ms),
        (REFUSAL_DENIED, until_ms)
    );
}

/// The machines that refused stay until they take part again.
#[test]
fn a_refusal_is_remembered_until_its_machine_accepts() {
    let r = RefuserSet::default();
    r.add("n2", "b");
    r.add("n1", "a");
    r.add("n2", "b");
    assert_eq!(r.names(), ["a", "b"]);
    r.accepted("n3");
    r.accepted("n1");
    assert_eq!(r.names(), ["b"]);
}

/// An invite join takes the waiting sign-in with the generation that ended its join; a sign-out since ends that generation,
/// so nothing signs the machine in again.
#[tokio::test]
async fn a_taken_sign_in_dies_with_its_generation() {
    let dialer = Arc::new(PipeDialer::new());
    dialer.offline.store(true, Ordering::SeqCst);
    let n = node(Fake::new(), Some(dialer), |_| {});
    sign_in(&n, live(&n, vec![member(3, "")])).await;
    assert!(n.acct.join_ctl().held.is_some());
    let taken = n.acct.take_account_join();
    assert!(taken.1.is_some() && n.acct.join_ctl().held.is_none());
    assert_eq!(
        n.acct.account_join_status(),
        None,
        "no conflict is left behind"
    );
    n.acct.cancel_account_join_non_blocking(true); // the sign-out
    assert!(!n.acct.own_account_join(taken.0, n.acct.joiner.run.child()));
    assert!(
        n.acct.finish_invite_join(Some(taken)).await,
        "asks for a sign-in"
    );
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 0);
}

/// The kept sign-in is wiped when its assertion expires.
#[tokio::test(start_paused = true)]
async fn a_kept_sign_in_goes_when_its_assertion_expires() {
    let n = node(Fake::new(), None, |_| {});
    let j = n.acct.cancel_account_join_non_blocking(true);
    assert!(
        n.acct
            .hold_sign_in(j, &live(&n, Vec::new()), "google", "u", None)
    );
    assert!(
        !n.acct
            .hold_sign_in(j + 1, &live(&n, Vec::new()), "google", "u", None)
    );
    // discipline-allow: test-fixed-sleep the clock is paused, so this moves it and waits for nothing
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(
        n.acct.join_ctl().held.is_some(),
        "the allowed clock difference is not over"
    );
    // discipline-allow: test-fixed-sleep the clock is paused, so this moves it and waits for nothing
    tokio::time::sleep(Duration::from_secs(62)).await;
    assert!(n.acct.join_ctl().held.is_none());
}

/// A node that keeps no account records (here: no account gate) never asks the service, which would leave the account with
/// a mesh nobody can bind.
#[tokio::test]
async fn a_reset_that_could_not_be_bound_is_never_asked_for() {
    let n = node(Fake::new(), None, |_| {});
    let st = start(&n, live(&n, vec![member(3, "")]), INTENT_FLEET_RESET).await;
    let ctx = n.acct.joiner.run.clone();
    let ask = |phrase: &str| FleetResetRequest {
        provider: "google".into(),
        login_url: String::new(),
        start: st.clone(),
        confirm_phrase: phrase.into(),
        recovery_code: Default::default(),
    };
    for phrase in ["reset fleet", "RESET FLEET"] {
        let e = n
            .acct
            .fleet_reset_complete(&ctx, ask(phrase))
            .await
            .unwrap_err();
        assert_eq!(e.code(), super::fleet_reset::BLOCKED, "{e}");
    }
    assert!(!n.acct.fleet_reset_running());
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 0);
}

/// What a code was started for survives a restart, and a sign-out forgets it.
#[test]
fn the_intent_of_a_start_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let home = goat2_pen_store::Home::open_dir_with(
        goat2_pen_proto::wire::ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let open = || Flights::load(Some(home.clone()), NOW, &|m| panic!("{m}"));
    let f = open();
    f.note_start_for("reset", true, 0, NOW + 1000, NOW).unwrap();
    f.note_start("plain", 0, NOW + 2000, NOW).unwrap();
    let f = open();
    assert_eq!(f.started_reset(&login_start_key("reset")), Some(true));
    assert_eq!(f.started_reset(&login_start_key("plain")), Some(false));
    assert_eq!(f.started_reset(&login_start_key("other")), None);
    f.forget().unwrap();
    assert_eq!(open().started_reset(&login_start_key("reset")), None);
}

/// The notice of a displaced machine: about one account and mesh, kept across a restart, ended by a refresh that works or by
/// a sign-in, and not brought back by an answer from before that.
#[tokio::test]
async fn the_displaced_notice_is_about_one_account_and_mesh() {
    let n = node(Fake::new(), None, |_| {});
    let a = &n.acct;
    let mesh = a.core.view().mesh_id.clone();
    let gone = ClientError::Displaced(DisplacedError {
        displaced_at_ms: NOW,
        actor_node_name: "new-laptop".into(),
    });
    let shown = || a.fleet_displaced("acct-1", &mesh);
    a.note_refresh(&a.refresh_mark(), "acct-1", Some(&gone));
    assert_eq!(shown().unwrap().actor_node_name, "new-laptop");
    assert!(a.fleet_displaced("acct-2", &mesh).is_none());
    assert!(a.fleet_displaced("acct-1", "another").is_none());
    let file = n.home.path("fleet-displaced.json");
    assert!(file.exists());
    let again = super::fleet_reset::FleetState::load(&n.home);
    assert!(again.has_notice(), "a restart keeps it");
    // another failure says nothing about it
    let other = ClientError::Sentinel(Sentinel::RateLimited);
    a.note_refresh(&a.refresh_mark(), "acct-1", Some(&other));
    assert!(shown().is_some());
    let late = a.refresh_mark();
    a.clear_fleet_displaced();
    assert!(shown().is_none() && !file.exists());
    a.note_refresh(&late, "acct-1", Some(&gone));
    assert!(shown().is_none(), "an answer from before the sign-in");
    a.note_refresh(&a.refresh_mark(), "acct-1", Some(&gone));
    a.note_refresh(&a.refresh_mark(), "acct-1", None);
    assert!(shown().is_none() && !file.exists());
}

/// `capabilities` of any shape never ends a sign-in; only a plain `true` counts.
#[test]
fn capabilities_of_an_unknown_shape_are_absent() {
    for (body, want) in [
        (r#"{}"#, false),
        (r#"{"capabilities":null}"#, false),
        (r#"{"capabilities":[1]}"#, false),
        (r#"{"capabilities":{"fleetReset":"true"}}"#, false),
        (r#"{"capabilities":{"fleetReset":false}}"#, false),
        (
            r#"{"capabilities":{"fleetReset":true,"recoveryCodes":true}}"#,
            true,
        ),
    ] {
        let t = unmarshal_token_for_tests(body).unwrap_or_else(|e| panic!("{body}: {e}"));
        assert_eq!(t.capabilities.fleet_reset, want, "{body}");
    }
}

/// A code from before a fleet reset is an expired one with its own text.
#[test]
fn a_superseded_sign_in_counts_as_expired() {
    let e = LoginErr::sentinel(Sentinel::FleetResetSuperseded);
    assert!(e.is(Sentinel::Expired) && e.is(Sentinel::FleetResetSuperseded));
    assert!(!LoginErr::sentinel(Sentinel::Expired).is(Sentinel::FleetResetSuperseded));
}

/// A dialer whose mesh sessions end with the close code set for a node (offline when none is).
struct Codes(Mutex<HashMap<String, u16>>);

impl AccountDialer for Codes {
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
        Box::pin(async { Err(SessionError::closed(close_code::OFFLINE)) })
    }
    fn open_mesh<'a>(
        &'a self,
        _c: DialCtx,
        _id: &'a Arc<PenIdentity>,
        _d: &'a [String],
        _r: &'a [String],
        _e: Option<&'a str>,
        n: &'a str,
        _noise: [u8; 32],
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<(MeshLink, String), (SessionError, String)>> {
        let code = lock(&self.0).get(n).copied();
        let code = code.unwrap_or(close_code::OFFLINE);
        Box::pin(async move { Err((SessionError::closed(code), String::new())) })
    }
}

/// b refuses the joiner once (it may hold a revoke of it) and goes away. The records the joiner was given say nothing of
/// that, so without the memory of the refusal the second attempt would adopt them.
#[tokio::test]
async fn a_refusal_is_not_forgotten_when_the_refuser_goes_offline() {
    let ident = |n: u8| PenIdentity::from_seeds([n; 32], [n + 100; 32]).unwrap();
    let (a, b, me) = (ident(1), ident(2), Arc::new(ident(3)));
    let dir = tempfile::tempdir().unwrap();
    let home = goat2_pen_store::Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let mut set = MeshFile::found(&home, record::EPOCH_SHARED, &a, "a", NOW)
        .unwrap()
        .set;
    for (id, name, nonce) in [(&b, "b", "A"), (me.as_ref(), "me", "Q")] {
        let nonce = nonce.repeat(21) + "A";
        let mut card = record::Card::make(
            id,
            ChannelTag::Release,
            &set.mesh_id.clone(),
            &a.node_id(),
            &nonce,
            name,
        )
        .unwrap();
        card.verify(ChannelTag::Release).unwrap();
        let admit = record::RecordFields {
            card: Some(card),
            ..record::RecordFields::default()
        };
        set.append(&a, record::TYPE_ADMIT, NOW + 1, &admit).unwrap();
    }
    let dialer = Codes(Mutex::default());
    let jc = JoinCtx::new(ChannelTag::Release, PqMode::Prefer, &me, &dialer);
    let r = Reach::new(vec!["wss://relay.test".into()], None, Cancel::new(), None);
    let refusers = RefuserSet::default();
    let attempt = |memory| {
        let (jc, r, s) = (&jc, &r, Mutex::new(set.clone()));
        async move { jc.finish_join_with(r, &s, &[], None, memory).await.2 }
    };
    lock(&dialer.0).insert(b.node_id(), close_code::NOT_ADMITTED);
    let e = attempt(Some(&refusers)).await.unwrap_err();
    assert_eq!(judge_join(&e, NOW), Verdict::Again, "{e}");
    assert_eq!(refusers.names(), ["b"]);
    lock(&dialer.0).clear();
    attempt(None)
        .await
        .expect("without the memory nobody refuses any more");
    let e = attempt(Some(&refusers)).await.unwrap_err();
    assert!(e.to_string().starts_with("b refused this machine"), "{e}");
    assert_eq!(judge_join(&e, NOW), Verdict::Again);
}

async fn begin_reset(n: &Node) -> Start {
    start(n, live(n, vec![member(3, "")]), INTENT_FLEET_RESET).await
}

async fn reset(n: &Node, st: &Start) -> Result<super::login::AccountLoginResult, LoginErr> {
    let ctx = n.acct.joiner.run.clone();
    let req = FleetResetRequest {
        provider: "google".into(),
        login_url: String::new(),
        start: st.clone(),
        confirm_phrase: "RESET FLEET".into(),
        recovery_code: Default::default(),
    };
    n.acct.fleet_reset_complete(&ctx, req).await
}

/// The sync before the checks can bring the record that makes them fail. Then the service is not asked.
#[tokio::test]
async fn a_record_the_sync_brings_stops_the_reset_before_the_service_is_asked() {
    let foreign = record::RecordFields {
        bind: Some(record::Account {
            login_url: "https://login.test".into(),
            login_key: record::LoginKey {
                kid: login_kid(&[7; 32]),
                pub_key: b64::encode(&[7; 32]),
            },
            sub: "somebody-else".into(),
            account_id: "acct-2".into(),
            provider: "google".into(),
        }),
        ..record::RecordFields::default()
    };
    let cases = [
        (record::TYPE_ACCOUNT, Some(foreign)),
        (record::TYPE_REVOKE, None),
    ];
    for (typ, fields) in cases {
        let n = bindable_node(Fake::new());
        let fields = fields.unwrap_or_else(|| record::RecordFields {
            subjects: Some(vec![n.acct.id.sign_pub_b64()]),
            ..record::RecordFields::default()
        });
        let st = begin_reset(&n).await;
        let acct = Arc::downgrade(&n.acct);
        *lock(&n.acct.joiner.fleet.after_sync) = Some(Arc::new(move || {
            acct.upgrade().unwrap().append_own(typ, &fields).unwrap();
        }));
        let e = reset(&n, &st).await.unwrap_err();
        assert_eq!(e.code(), super::fleet_reset::BLOCKED, "{typ}: {e}");
        assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 0, "{typ}");
        assert!(!n.acct.hooks.membership().unwrap().joining_out());
    }
}

/// A deletion (and a sign-out) that begins while the service answers wins over the answer: nothing is bound or signed in.
#[tokio::test]
async fn a_deletion_during_the_reset_call_is_not_undone() {
    let n = bindable_node(Fake::new());
    let st = begin_reset(&n).await;
    let acct = Arc::downgrade(&n.acct);
    *lock(&n.fake.reset_hook) = Some(Arc::new(move || {
        assert!(acct.upgrade().unwrap().begin_account_deletion());
    }));
    let e = reset(&n, &st).await.unwrap_err();
    assert!(e.is(Sentinel::AccountDeleting), "{e}");
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 1);
    assert!(n.acct.core.view().account.is_none());
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 0);
    assert!(!n.home.path("fleet-reset-pending.json").exists());
}

/// The service made this mesh the account's and the binding could not be saved here: the same request finishes it, without
/// asking the service again.
#[cfg(unix)]
#[tokio::test]
async fn a_bind_that_fails_after_the_reset_is_finished_by_the_same_sign_in() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |n: &Node, m| {
        std::fs::set_permissions(n.home.dir(), std::fs::Permissions::from_mode(m)).unwrap()
    };
    let n = bindable_node(Fake::new());
    let st = begin_reset(&n).await;
    let dir = n.home.dir().to_owned();
    *lock(&n.fake.reset_hook) = Some(Arc::new(move || {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    }));
    let e = reset(&n, &st).await;
    let writable = std::fs::write(n.home.path("probe"), "").is_ok();
    mode(&n, 0o700);
    if writable {
        eprintln!("NOT RUN: this user writes to read-only folders");
        return;
    }
    let e = e.unwrap_err();
    assert_eq!(e.code(), super::fleet_reset::BIND_PENDING, "{e}");
    assert!(e.to_string().contains("ermission denied"), "{e}");
    // The same holds for a mesh that replaces this one: nothing that depends on the swap runs before it is on disk.
    mode(&n, 0o500);
    let mut swapped = false;
    let r = n.acct.core.replace_mesh_with(|_| Ok(()), || swapped = true);
    mode(&n, 0o700);
    assert!(r.is_err() && !swapped);
    *lock(&n.fake.reset_hook) = None;
    let r = reset(&n, &st).await.unwrap();
    assert_eq!(r.intent, INTENT_FLEET_RESET);
    assert_eq!(r.mesh_join.unwrap().state, "bound");
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 1);
    assert_eq!(
        n.acct.core.view().account.as_ref().unwrap().account_id,
        "acct-1"
    );
    assert!(n.acct.join_ctl().held.is_none());
}
/// A person closes the confirmation page and starts over: the first poll goes on and holds up nothing. A confirmation that
/// comes between two requests is not lost.
#[tokio::test]
async fn a_reset_sign_in_nobody_confirms_holds_up_nothing() {
    let n = bindable_node_with(Fake::gated(), |o| {
        o.fleet_reset_confirm = Duration::from_millis(20)
    });
    let st = begin_reset(&n).await;
    for _ in 0..2 {
        let e = reset(&n, &st).await.unwrap_err();
        assert_eq!(e.code(), super::fleet_reset::WAITING, "{e}");
        assert!(!n.acct.fleet_reset_running());
    }
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 0);
    n.fake.release_polls();
    let done = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match reset(&n, &st).await {
                Err(e) if e.code() == super::fleet_reset::WAITING => {}
                r => return r,
            }
        }
    });
    let r = done.await.expect("the reset ended").unwrap();
    assert_eq!(r.mesh_join.unwrap().state, "bound");
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 1);
}

/// The same person starts over while the first code's poll still runs: the second code finishes at once.
#[tokio::test]
async fn a_second_reset_start_does_not_wait_for_the_first() {
    let n = bindable_node_with(Fake::gated(), |o| {
        o.fleet_reset_confirm = Duration::from_millis(20)
    });
    *lock(&n.fake.gated_code) = Some("dev-code".into());
    let first = begin_reset(&n).await;
    let e = reset(&n, &first).await.unwrap_err();
    assert_eq!(e.code(), super::fleet_reset::WAITING, "{e}");
    *lock(&n.fake.start_code) = "second".into();
    let second = begin_reset(&n).await;
    let r = reset(&n, &second).await.unwrap();
    assert_eq!(r.mesh_join.unwrap().state, "bound");
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 1);
}

/// A page confirmed after the person went on with something newer (which moves the join generation) ends none of that.
#[tokio::test]
async fn an_old_reset_confirmed_late_does_not_end_a_newer_sign_in() {
    let n = bindable_node_with(Fake::gated(), |o| {
        o.fleet_reset_confirm = Duration::from_millis(20)
    });
    let st = begin_reset(&n).await;
    let e = reset(&n, &st).await.unwrap_err();
    assert_eq!(e.code(), super::fleet_reset::WAITING, "{e}");
    let newer = n.acct.cancel_account_join_non_blocking(true);
    n.fake.release_polls();
    let e = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let e = reset(&n, &st).await.unwrap_err();
            if e.code() != super::fleet_reset::WAITING {
                return e;
            }
        }
    })
    .await
    .expect("the old sign-in ended");
    assert_eq!(e.code(), super::fleet_reset::SIGN_IN, "{e}");
    assert_eq!(n.acct.join_ctl().join_gen, newer);
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 0);
}

/// Nothing is asked of the service while this machine leaves its mesh, or for a sign-in that names no account.
#[tokio::test]
async fn a_reset_during_a_leave_or_without_an_account_is_never_asked_for() {
    let n = bindable_node(Fake::new());
    let leaving = &n.acct.hooks.membership().unwrap().leaving;
    leaving.store(true, Ordering::SeqCst);
    let st = begin_reset(&n).await;
    let e = reset(&n, &st).await.unwrap_err();
    assert_eq!(e.code(), super::fleet_reset::BLOCKED, "{e}");
    leaving.store(false, Ordering::SeqCst);

    let n = bindable_node(Fake::new());
    let mut tok = live(&n, vec![member(3, "")]);
    tok.assertion.as_mut().unwrap().claims.account_id.clear();
    let st = start(&n, tok, INTENT_FLEET_RESET).await;
    let e = reset(&n, &st).await.unwrap_err();
    assert_eq!(e.code(), super::fleet_reset::BLOCKED, "{e}");
    assert_eq!(n.fake.fleet_resets.load(Ordering::SeqCst), 0);
    assert!(n.acct.join_ctl().held.is_none());
}

/// The account moved to another fleet while this mesh still carries its binding: the waiting sign-in is not finished here.
/// The same sign-in is finished when the service named this mesh.
#[tokio::test]
async fn an_invite_to_a_mesh_the_account_left_asks_for_a_sign_in() {
    use sha2::{Digest as _, Sha256};
    let key = PenIdentity::from_seeds([9; 32], [109; 32]).unwrap();
    let kid = login_kid(key.sign_pub());
    for (this_mesh, registers) in [(false, 0), (true, 1)] {
        let n = bindable_node(Fake::new());
        let bind = record::RecordFields {
            bind: Some(record::Account {
                login_url: "https://login.test".into(),
                login_key: record::LoginKey {
                    kid: kid.clone(),
                    pub_key: key.sign_pub_b64(),
                },
                sub: "sub-acct-1".into(),
                account_id: "acct-1".into(),
                provider: "google".into(),
            }),
            ..record::RecordFields::default()
        };
        n.acct.append_own(record::TYPE_ACCOUNT, &bind).unwrap();
        let iat = n.acct.now_ms() / 1000;
        let body = serde_json::to_vec(&serde_json::json!({
            "v": 1, "iss": "https://login.test", "kid": kid, "sub": "sub-acct-1", "email": "person@example.com",
            "signPub": n.acct.id.sign_pub_b64(), "noisePub": n.acct.id.noise_pub_b64(), "iat": iat, "exp": iat + 600,
            "accountId": "acct-1", "provider": "google",
        }))
        .unwrap();
        let mut digest = b"pen-login/1 assertion".to_vec();
        digest.extend_from_slice(&Sha256::digest(&body));
        let sig = key.sign_ed25519(&digest).unwrap();
        let mut tok = live(&n, vec![member(3, "")]);
        tok.assertion =
            Some(Assertion::parse_b64(&b64::encode(&body), &b64::encode(&sig)).unwrap());
        if this_mesh {
            tok.mesh.as_mut().unwrap().mesh_id = n.acct.core.view().mesh_id.clone();
        }
        let join_gen = n.acct.cancel_account_join_non_blocking(true);
        let url = "https://login.test";
        assert!(n.acct.hold_sign_in(join_gen, &tok, "google", url, None));
        let taken = n.acct.take_account_join();
        assert!(taken.1.is_some());
        n.acct.finish_invite_join(Some(taken)).await;
        let seen = n.fake.registers.load(Ordering::SeqCst);
        assert_eq!(seen, registers, "the service named this mesh: {this_mesh}");
    }
}

/// A newer sign-in that ends in a conflict ends the older one all the same.
#[tokio::test]
async fn a_newer_sign_in_with_a_conflict_ends_the_older_one() {
    let dialer = Arc::new(PipeDialer::new());
    dialer.offline.store(true, Ordering::SeqCst);
    let n = node(Fake::new(), Some(dialer), |_| {});
    sign_in(&n, live(&n, vec![member(3, "")])).await;
    let before = n.acct.join_ctl().join_gen;
    assert!(n.acct.join_ctl().held.is_some());
    *lock(&n.fake.start_code) = "second".into();
    let st = start(&n, live(&n, vec![member(3, "")]), "").await;
    let ctx = n.acct.joiner.run.clone();
    let r = n
        .acct
        .account_login_complete_device_with_options(&ctx, "google", "", st, true)
        .await
        .unwrap();
    assert_eq!(r.mesh_join.unwrap().state, "conflict_non_solo");
    let j = n.acct.join_ctl();
    assert!(j.held.is_none() && j.join_gen != before);
}

/// A listed phone does not hide that every machine refused.
#[tokio::test]
async fn a_listed_phone_does_not_hide_that_every_machine_refused() {
    let n = node(Fake::new(), None, |_| {});
    *lock(&n.fake.join_outcome) = Some(Err(JoinError::Refused {
        reason: "not a member".into(),
        not_member: true,
        denied_until_ms: 0,
    }));
    let st = sign_in(&n, live(&n, vec![member(3, ""), member(5, "phone")])).await;
    assert_eq!(
        (st.state.as_str(), st.refusal_code.as_str()),
        ("refused", REFUSAL_NOT_MEMBER)
    );
}
