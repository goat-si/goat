//! G2b for lane P2-H with the Rust phone: a daemon in this process with the sessions and clients lanes admits phones
//! and browsers as Go does (`pen/internal/daemon/clients.go:122-363`, `accept.go:109-183`, `temp_web.go:206-334`): a
//! listed phone delivered with its identity line, Go's refusal order (both credentials plain 4401 before the explained
//! `unregistered`, `unlisted` only for a vouched list), a same-account browser with a login assertion, a service
//! pairing that spends and burns its invite, the phone slot caps and roaming (4429, 4409), and the synchronous cuts: a
//! list drop and a registration's end (4401, before the hook returns), the fail-closed state (4404).
#![cfg(unix)]

#[path = "p2h_support.rs"]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_pen_net::conn::Link as _;
use goat2_pen_node::clients::activity::{PHONE_GONE_AFTER, PHONE_SILENT_AFTER};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::noise::{KIND_JOIN, KIND_SESSION, SessionPayload, pair_sas};
use goat2_pen_proto::stream::StreamRecord;
use goat2_pen_proto::wire::close_code;
use support::*;
use support::{Gate, RustPhone};

fn goat2() -> SessionPayload {
    SessionPayload::service("goat2", true)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listed_phone_reaches_the_program_with_its_identity_line() {
    let h = H::start().await;
    let phone = PenIdentity::generate().unwrap();
    h.regs.list(vec![H::entry(&phone)]);
    let s = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    let j = h.program.line(0).await;
    let k = h.node.core.keys();
    assert_eq!(j["v"], 1);
    assert_eq!(j["self"], k.node_id.as_str());
    assert_eq!(j["mesh"], h.node.mesh_id().as_str());
    assert_eq!(j["client"]["id"], H::entry(&phone).id.as_str());
    assert_eq!(j["client"]["noisePub"], phone.noise_pub_b64().as_str());
    assert!(j["client"].get("accountVerified").is_none());
    assert_eq!(j["stream"], "goat2");
    s.send_data(b"hello").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"hello");
    assert_eq!(h.clients.phone_slots().total(), 1);
    s.conn.close(close_code::NORMAL).await;
    let c = std::sync::Arc::clone(&h.clients);
    until("the session ended", || {
        c.client_sessions().is_empty() && c.phone_slots().total() == 0
    })
    .await;
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refusals_follow_gos_order() {
    let h = H::start().await;
    let phone = PenIdentity::generate().unwrap();
    let assertion = h.login.assertion(phone.noise_pub(), &phone.sign_pub_b64());
    let mut both = goat2();
    both.assertion = Some(assertion);
    both.temp_web_grant = Some(Default::default());

    // No live goat2 registration: explained "unregistered", but both credentials are refused plainly first.
    h.regs.st.lock().unwrap().id = None;
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Explained("unregistered".into()))
    );
    assert_eq!(
        h.open(&phone, KIND_SESSION, &both, None).await.err(),
        Some(Refused::Code(4401))
    );

    // A list nobody vouched for is no definite answer; a vouched one that does not name the key is "unlisted".
    h.regs.st.lock().unwrap().id = Some(REG.into());
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Code(4401)),
        "gen 0"
    );
    h.regs
        .list(vec![H::entry(&PenIdentity::generate().unwrap())]);
    h.regs.st.lock().unwrap().vouched = 0;
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Code(4401)),
        "not vouched"
    );
    h.regs
        .list(vec![H::entry(&PenIdentity::generate().unwrap())]);
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Explained("unlisted".into()))
    );
    assert_eq!(
        h.open(&phone, KIND_SESSION, &both, None).await.err(),
        Some(Refused::Code(4401))
    );
    assert_eq!(
        h.open(
            &phone,
            KIND_SESSION,
            &SessionPayload::service("other", true),
            None
        )
        .await
        .err(),
        Some(Refused::Code(4401))
    );

    // A listed key may not bring a grant along.
    h.regs.list(vec![H::entry(&phone)]);
    let mut grant = goat2();
    grant.temp_web_grant = Some(Default::default());
    assert!(matches!(
        h.open(&phone, KIND_SESSION, &grant, None).await.err(),
        Some(Refused::Code(_))
    ));
    assert!(h.program.lines.lock().unwrap().is_empty());
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_same_account_browser_is_admitted_by_its_assertion() {
    let h = H::start().await;
    h.regs.list(vec![]);
    let browser = PenIdentity::generate().unwrap();
    let mut p = goat2();
    p.assertion = Some(
        h.login
            .assertion(browser.noise_pub(), &browser.sign_pub_b64()),
    );
    let s = h.open(&browser, KIND_SESSION, &p, None).await.unwrap();
    let j = h.program.line(0).await;
    assert_eq!(j["client"]["accountVerified"], true);
    assert_eq!(
        j["client"]["id"],
        goat2_pen_node::clients::web_account_client_id(browser.noise_pub()).as_str()
    );
    s.send_data(b"x").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"x");

    // An assertion for another key, a denied signing key, or a deletion in progress: plain 4401.
    let other = PenIdentity::generate().unwrap();
    let mut stolen = goat2();
    stolen.assertion = Some(
        h.login
            .assertion(browser.noise_pub(), &browser.sign_pub_b64()),
    );
    assert_eq!(
        h.open(&other, KIND_SESSION, &stolen, None).await.err(),
        Some(Refused::Code(4401))
    );
    let late = PenIdentity::generate().unwrap();
    let mut denied = goat2();
    denied.assertion = Some(h.login.assertion(late.noise_pub(), &late.sign_pub_b64()));
    h.account.denied.lock().unwrap().insert(late.sign_pub_b64());
    assert_eq!(
        h.open(&late, KIND_SESSION, &denied, None).await.err(),
        Some(Refused::Code(4401))
    );
    h.account.denied.lock().unwrap().clear();
    h.account
        .deleting
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        h.open(&late, KIND_SESSION, &denied, None).await.err(),
        Some(Refused::Code(4401))
    );
    h.account
        .deleting
        .store(false, std::sync::atomic::Ordering::SeqCst);

    // The account reset closes the browser before it returns.
    h.clients.account_reset().await.unwrap();
    assert_eq!(s.closed().await, 4401);
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pairing_spends_then_burns_its_invite() {
    let h = H::start().await;
    let psk: [u8; 32] = rand::random();
    let id = encode_b64url(&[7u8; 12]);
    h.regs.st.lock().unwrap().invite = Some(Invite {
        instance: 1,
        id: id.clone(),
        psk,
        expires_ms: now_ms() + 600_000,
        budget: 1,
        burned: false,
    });
    let phone = PenIdentity::generate().unwrap();
    let wrong = PenIdentity::generate().unwrap();
    // A wrong PSK spends the answer but never confirms: the invite is exhausted, not burned.
    let bad = h
        .open(
            &wrong,
            KIND_JOIN,
            &SessionPayload::service_pair(&id, "goat2"),
            Some([1; 32]),
        )
        .await;
    assert_eq!(bad.err(), Some(Refused::BadMessage2));
    assert_eq!(
        h.regs.st.lock().unwrap().told,
        vec![format!("invite-exhausted {id}")]
    );
    assert_eq!(
        h.open(
            &phone,
            KIND_JOIN,
            &SessionPayload::service_pair(&id, "goat2"),
            Some(psk)
        )
        .await
        .err(),
        Some(Refused::Code(4401)),
        "no budget left"
    );
    h.regs.st.lock().unwrap().invite.as_mut().unwrap().budget = 1;
    let s = h
        .open(
            &phone,
            KIND_JOIN,
            &SessionPayload::service_pair(&id, "goat2"),
            Some(psk),
        )
        .await
        .unwrap();
    let j = h.program.line(0).await;
    assert_eq!(j["pairing"]["invite"], id.as_str());
    assert_eq!(j["pairing"]["noisePub"], phone.noise_pub_b64().as_str());
    assert_eq!(
        j["pairing"]["sas"],
        encode_b64url(&pair_sas(&s.handshake_hash)).as_str()
    );
    assert!(
        h.regs
            .st
            .lock()
            .unwrap()
            .told
            .contains(&format!("invite-burned {id}"))
    );
    s.send_data(b"pair").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"pair");
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_list_drop_and_a_registration_end_close_their_sessions_before_returning() {
    let h = H::start().await;
    let (a, b) = (
        PenIdentity::generate().unwrap(),
        PenIdentity::generate().unwrap(),
    );
    h.regs.list(vec![H::entry(&a), H::entry(&b)]);
    let sa = h.open(&a, KIND_SESSION, &goat2(), None).await.unwrap();
    let sb = h.open(&b, KIND_SESSION, &goat2(), None).await.unwrap();
    h.program.line(1).await;
    let keep = vec![H::entry(&b)];
    h.regs.list(keep.clone());
    h.clients.clients_changed(REG, &keep).await;
    assert!(
        h.clients
            .client_sessions()
            .iter()
            .all(|l| l.remote != a.noise_pub_b64()),
        "closed before returning"
    );
    assert_eq!(sa.closed().await, 4401);
    sb.send_data(b"still").await.unwrap();
    assert_eq!(sb.recv_data().await.unwrap(), b"still");
    h.regs.st.lock().unwrap().id = None;
    h.clients.registration_ended(REG).await;
    assert!(h.clients.client_sessions().is_empty());
    assert_eq!(sb.closed().await, 4401);
    assert_eq!(h.clients.phone_slots().total(), 0);
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fail_closed_state_cuts_client_sessions_with_4404() {
    let h = H::start().await;
    let phone = PenIdentity::generate().unwrap();
    h.regs.list(vec![H::entry(&phone)]);
    let s = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    h.program.line(0).await;
    h.node.core.enter_fail_closed("test");
    assert_eq!(s.closed().await, 4404);
    let c = std::sync::Arc::clone(&h.clients);
    until("the session left the book", || {
        c.client_sessions().is_empty()
    })
    .await;
    assert!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.is_err(),
        "nothing is admitted after"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_past_its_four_slots_replaces_its_oldest_session() {
    let h = H::start().await;
    let phone = PenIdentity::generate().unwrap();
    h.regs.list(vec![H::entry(&phone)]);
    let mut open = Vec::new();
    for i in 0..4 {
        open.push(h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap());
        h.program.line(i).await;
    }
    assert_eq!(h.clients.phone_slots().of_key(&phone.noise_pub_b64()), 4);
    let fifth = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    assert_eq!(
        open[0].closed().await,
        close_code::REPLACED,
        "the oldest session made way"
    );
    h.program.line(4).await;
    fifth.send_data(b"new").await.unwrap();
    assert_eq!(fifth.recv_data().await.unwrap(), b"new");
    assert_eq!(h.clients.phone_slots().of_key(&phone.noise_pub_b64()), 4);
    h.node.stop().await;
}

/// A daemon whose clock of phones' silence the returned function moves.
async fn clocked() -> (H, impl Fn(Duration)) {
    let at = Arc::new(Mutex::new(Instant::now()));
    let clock = Arc::clone(&at);
    let h =
        H::start_with(move |cfg| cfg.phone_now = Arc::new(move || *clock.lock().unwrap())).await;
    (h, move |d| *at.lock().unwrap() += d)
}

async fn answers(phones: &[&RustPhone]) {
    for p in phones {
        p.send_data(b"here").await.unwrap();
        assert_eq!(p.recv_data().await.unwrap(), b"here");
    }
}

/// `activity_test.go`: a phone's silent session makes way before its oldest one, which may be its live one, and on a
/// full path (every link here is on one) a phone is refused 4429 only while its own session there is not silent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phones_silent_session_makes_way_for_its_new_one() {
    let (h, pass) = clocked().await;
    let [a, b, c] = std::array::from_fn(|_| PenIdentity::generate().unwrap());
    h.regs.list(vec![H::entry(&a), H::entry(&b), H::entry(&c)]);
    let mut open = Vec::new();
    for i in 0..4 {
        open.push(h.open(&a, KIND_SESSION, &goat2(), None).await.unwrap());
        h.program.line(i).await;
    }
    pass(PHONE_SILENT_AFTER);
    answers(&[&open[0], &open[1], &open[3]]).await;
    let fifth = h.open(&a, KIND_SESSION, &goat2(), None).await.unwrap();
    assert_eq!(open[2].closed().await, close_code::REPLACED);
    answers(&[&open[0], &open[1], &open[3], &fifth]).await;

    // Four of a's, three of b's and one of c's fill the path.
    let mut others = Vec::new();
    for p in [&b, &b, &b, &c] {
        others.push(h.open(p, KIND_SESSION, &goat2(), None).await.unwrap());
    }
    answers(&others.iter().collect::<Vec<_>>()).await;
    assert_eq!(h.clients.phone_slots().total(), 8);
    let busy = h.open(&c, KIND_SESSION, &goat2(), None).await;
    assert_eq!(busy.err(), Some(Refused::Code(close_code::CAPS)));
    pass(PHONE_SILENT_AFTER);
    let again = h.open(&c, KIND_SESSION, &goat2(), None).await.unwrap();
    assert_eq!(others[3].closed().await, close_code::REPLACED);
    answers(&[&again, &others[0], &open[0]]).await;
    assert_eq!(h.clients.phone_slots().total(), 8);
    h.node.stop().await;
}

/// `activity_test.go`: a phone that is gone never answers the end of its program's stream. Its session ends (4408) and
/// its slot returns 30 s after the later of the program's close and the phone's last record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_whose_program_closed_ends_when_the_phone_stays_silent() {
    let (h, pass) = clocked().await;
    let phone = PenIdentity::generate().unwrap();
    h.regs.list(vec![H::entry(&phone)]);
    let s = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    s.send_data(ANSWER_LATER).await.unwrap();
    assert!(
        matches!(
            StreamRecord::decode(&s.recv_raw().await.unwrap()).unwrap(),
            StreamRecord::Credit(_)
        ),
        "the request reached the program"
    );
    // The program took 10 minutes for its answer: the phone has that long after it to take it.
    pass(Duration::from_secs(600));
    h.program.later.notify_one();
    assert_eq!(s.recv_data().await.unwrap(), b"answer");
    assert_eq!(s.recv_data().await.unwrap(), b"", "the program's end");
    // A record in between starts the time again: a slow phone still returns credit.
    let ms = Duration::from_millis(1);
    pass(PHONE_GONE_AFTER - ms);
    s.send_raw(&StreamRecord::Credit(6).encode().unwrap())
        .await
        .unwrap();
    let live = h.clients.client_sessions().remove(0);
    until("the credit", || live.activity.silence().0.is_zero()).await;
    pass(PHONE_GONE_AFTER - ms);
    assert_eq!(live.claimed(), None, "the phone still took the answer");
    pass(ms);
    assert_eq!(s.closed().await, close_code::TIMEOUT);
    let c = Arc::clone(&h.clients);
    until("the slot returned", || c.phone_slots().total() == 0).await;
    h.node.stop().await;
}

/// Starts a pairing whose registration pauses inside the burn; returns the phone's session and the gate's release.
async fn paused_pairing(h: &H) -> (RustPhone, String, std::sync::mpsc::Sender<()>, [u8; 32]) {
    let psk: [u8; 32] = rand::random();
    let id = encode_b64url(&[5u8; 12]);
    let (reached, reached_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    {
        let mut st = h.regs.st.lock().unwrap();
        st.invite = Some(Invite {
            instance: 1,
            id: id.clone(),
            psk,
            expires_ms: now_ms() + 600_000,
            budget: 2,
            burned: false,
        });
        st.burn_gate = Some(Gate {
            reached,
            release: release_rx,
        });
    }
    let phone = PenIdentity::generate().unwrap();
    let s = h
        .open(
            &phone,
            KIND_JOIN,
            &SessionPayload::service_pair(&id, "goat2"),
            Some(psk),
        )
        .await
        .unwrap();
    tokio::task::spawn_blocking(move || reached_rx.recv_timeout(WAIT))
        .await
        .unwrap()
        .expect("the registration reached its burn");
    (s, id, release, psk)
}

/// Review round 1, P1 1: a hook that selected a session published before its registration checks must return when
/// those checks then fail (the session's end is armed before the publication).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hook_waiting_on_a_session_whose_registration_fails_returns() {
    let h = H::start().await;
    let (s, _, release, _) = paused_pairing(&h).await;
    assert_eq!(
        h.clients.client_sessions().len(),
        1,
        "published, its burn paused"
    );
    let c = std::sync::Arc::clone(&h.clients);
    let ended = tokio::spawn(async move { c.registration_ended(REG).await });
    let c = std::sync::Arc::clone(&h.clients);
    until("the hook claimed the session", || {
        c.client_sessions().iter().all(|l| l.claimed().is_some())
    })
    .await;
    // The invite is cancelled before the burn, so the registration fails.
    h.regs.st.lock().unwrap().invite = None;
    release.send(()).unwrap();
    tokio::time::timeout(WAIT, ended)
        .await
        .expect("the hook returned")
        .unwrap();
    assert_eq!(s.closed().await, 4401);
    assert!(h.clients.client_sessions().is_empty());
    assert_eq!(h.clients.phone_slots().total(), 0);
    h.node.stop().await;
}

/// Review round 1, P1 2: a pairing burns only the invite instance that answered its message 1, never a later invite
/// that took the same id.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pairing_never_burns_a_later_invite_with_the_same_id() {
    let h = H::start().await;
    let (s, id, release, psk) = paused_pairing(&h).await;
    h.regs.st.lock().unwrap().invite = Some(Invite {
        instance: 2,
        id: id.clone(),
        psk,
        expires_ms: now_ms() + 600_000,
        budget: 4,
        burned: false,
    });
    release.send(()).unwrap();
    assert_eq!(s.closed().await, 4401);
    {
        let st = h.regs.st.lock().unwrap();
        assert!(
            !st.invite.as_ref().unwrap().burned,
            "the new invite is untouched"
        );
        assert!(!st.told.iter().any(|t| t.starts_with("invite-burned")));
    }
    h.node.stop().await;
}
