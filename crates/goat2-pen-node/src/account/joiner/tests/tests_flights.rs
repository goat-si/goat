//! Device login flights and the sign-in fence: the cases of Go's `login_flight_test.go`,
//! `login_flight_deadline_test.go` and `login_fence_test.go`, against the seam doubles.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::flights::{Flights, LOGIN_STARTS_FILE};
use super::login::AccountLoginResult;
use super::seams::LoginErr;
use super::testkit::{Fake, Node, lock, node, token};
use crate::account::Account;
use crate::account::client::{Sentinel, Start};

/// The bound of any wait in these tests.
const WAIT: Duration = Duration::from_secs(10);

fn start_of(r: &AccountLoginResult, expires_in: i64) -> Start {
    Start {
        device_code: r.device_code.clone(),
        user_code: r.user_code.clone(),
        verification_uri: r.verification_uri.clone(),
        provider: r.provider.clone(),
        interval: 1,
        expires_in,
        ..Start::default()
    }
}

async fn begin(n: &Node) -> AccountLoginResult {
    n.acct
        .account_login(&n.acct.joiner.run, "google", "", false)
        .await
        .unwrap()
}

fn complete(
    a: &Arc<Account>,
    st: Start,
) -> tokio::task::JoinHandle<Result<AccountLoginResult, LoginErr>> {
    let a = Arc::clone(a);
    tokio::spawn(async move {
        let ctx = a.joiner.run.clone();
        a.account_login_complete_device_with_options(&ctx, "google", "", st, false)
            .await
    })
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(
            tokio::time::Instant::now() < end,
            "timed out waiting for {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition (until), never a sleep then read
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn done(
    h: tokio::task::JoinHandle<Result<AccountLoginResult, LoginErr>>,
) -> Result<AccountLoginResult, LoginErr> {
    tokio::time::timeout(WAIT, h)
        .await
        .expect("completion ended")
        .unwrap()
}

/// TestDeviceLoginConcurrentCompletionsShareOneRedemption.
#[tokio::test]
async fn concurrent_completions_share_one_redemption() {
    let n = node(Fake::gated(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    assert_eq!(s.device_code, "dev-code");
    assert_eq!(s.user_code, "USER-CODE");
    let calls: Vec<_> = (0..3)
        .map(|_| complete(&n.acct, start_of(&s, 600)))
        .collect();
    until("the first poll", || {
        n.fake.waits.load(Ordering::SeqCst) == 1
    })
    .await;
    n.fake.release_polls();
    for c in calls {
        let r = done(c).await.unwrap();
        assert_eq!(
            r.device_code, "dev-code",
            "each caller gets its own code back"
        );
        assert!(r.account.bound);
    }
    assert_eq!(n.fake.waits.load(Ordering::SeqCst), 1);
    assert_eq!(n.fake.registers.load(Ordering::SeqCst), 1);
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 1);
    assert_eq!(lock(&n.fake.binds).len(), 1);
}

/// TestDeviceLoginCompletionAfterRedeemedReturnsSameOutcome.
#[tokio::test]
async fn completion_after_redeemed_returns_the_same_outcome() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    let first = done(complete(&n.acct, start_of(&s, 600))).await.unwrap();
    let again = done(complete(&n.acct, start_of(&s, 600))).await.unwrap();
    assert_eq!(
        n.fake.waits.load(Ordering::SeqCst),
        1,
        "a redeemed code is never polled again"
    );
    assert_eq!(first.account, again.account);
    assert_eq!(again.device_code, "dev-code");
    let st = n.acct.account_join_status().unwrap();
    assert_eq!(st.state, "bound");
}

/// TestDeviceLoginConcurrentCompletionsShareTheRealFailure.
#[tokio::test]
async fn concurrent_completions_share_the_real_failure() {
    let n = node(Fake::gated(), None, |_| {});
    n.fake.answer(Err(LoginErr::sentinel(Sentinel::Denied)));
    let s = begin(&n).await;
    let a = complete(&n.acct, start_of(&s, 600));
    until("the first poll", || {
        n.fake.waits.load(Ordering::SeqCst) == 1
    })
    .await;
    let b = complete(&n.acct, start_of(&s, 600));
    // discipline-allow: test-fixed-sleep lets the second completion join the gated poll; both end Denied whether it joined or polled itself
    tokio::time::sleep(Duration::from_millis(20)).await;
    n.fake.release_polls();
    assert_eq!(
        done(a).await.unwrap_err(),
        LoginErr::sentinel(Sentinel::Denied)
    );
    assert_eq!(
        done(b).await.unwrap_err(),
        LoginErr::sentinel(Sentinel::Denied)
    );
    // The service ended the code: the outcome is kept, a later completion gets it without a poll.
    assert_eq!(
        done(complete(&n.acct, start_of(&s, 600)))
            .await
            .unwrap_err(),
        LoginErr::sentinel(Sentinel::Denied)
    );
    assert_eq!(n.fake.waits.load(Ordering::SeqCst), 1);
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 0);
}

/// TestDeviceLoginWaiterTakesOverWhenTheLeaderTimesOut.
#[tokio::test]
async fn a_waiter_takes_over_when_the_leader_times_out() {
    let n = node(Fake::gated(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    let leader = complete(&n.acct, start_of(&s, 1));
    until("the leader's poll", || {
        n.fake.waits.load(Ordering::SeqCst) == 1
    })
    .await;
    let waiter = complete(&n.acct, start_of(&s, 600));
    assert_eq!(done(leader).await.unwrap_err(), LoginErr::DeadlineExceeded);
    until("the waiter's own poll", || {
        n.fake.waits.load(Ordering::SeqCst) == 2
    })
    .await;
    n.fake.release_polls();
    assert!(done(waiter).await.is_ok());
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 1);
}

/// TestDeviceLoginShortWaiterEndsAtItsOwnDeadline.
#[tokio::test]
async fn a_short_waiter_ends_at_its_own_deadline() {
    let n = node(Fake::gated(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    let leader = complete(&n.acct, start_of(&s, 600));
    until("the leader's poll", || {
        n.fake.waits.load(Ordering::SeqCst) == 1
    })
    .await;
    let short = complete(&n.acct, start_of(&s, 1));
    assert_eq!(done(short).await.unwrap_err(), LoginErr::DeadlineExceeded);
    assert!(!leader.is_finished(), "the leader still polls");
    n.fake.release_polls();
    assert!(done(leader).await.is_ok());
    assert_eq!(n.fake.waits.load(Ordering::SeqCst), 1);
}

/// TestDeviceLoginPollAnsweredAfterTheDeadlineStillSignsIn (#4131).
#[tokio::test]
async fn a_poll_answered_after_the_deadline_still_signs_in() {
    let n = node(Fake::gated(), None, |_| {});
    n.fake.poll_in_flight.store(true, Ordering::SeqCst);
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    let short = complete(&n.acct, start_of(&s, 1));
    until("the poll", || n.fake.waits.load(Ordering::SeqCst) == 1).await;
    let long = complete(&n.acct, start_of(&s, 600));
    // discipline-allow: test-fixed-sleep outlasts the short completion's 1 s deadline (the deadline under test) after the poll proved it started
    tokio::time::sleep(Duration::from_millis(1300)).await;
    n.fake.release_polls();
    assert!(
        done(short).await.is_ok(),
        "the answer of the poll still signs in"
    );
    assert!(
        done(long).await.is_ok(),
        "the long poll that joined the flight gets it too"
    );
    assert_eq!(n.fake.waits.load(Ordering::SeqCst), 1);
}

/// TestDeviceLoginFenceRefusesACodeStartedBeforeSignOut.
#[tokio::test]
async fn the_fence_refuses_a_code_started_before_sign_out() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    n.acct.forget_login_starts().unwrap();
    assert_eq!(
        done(complete(&n.acct, start_of(&s, 600)))
            .await
            .unwrap_err(),
        LoginErr::Forgotten
    );
    assert_eq!(
        n.fake.waits.load(Ordering::SeqCst),
        0,
        "a fenced code is never polled"
    );
}

/// TestDeviceLoginFenceRefusesACodeThisDaemonDidNotStart.
#[tokio::test]
async fn the_fence_refuses_a_code_this_daemon_did_not_start() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let st = Start {
        device_code: "someone-elses".into(),
        ..Start::default()
    };
    assert_eq!(
        done(complete(&n.acct, st)).await.unwrap_err(),
        LoginErr::Forgotten
    );
    let blank = Start::default();
    assert_eq!(
        done(complete(&n.acct, blank))
            .await
            .unwrap_err()
            .to_string(),
        "deviceCode is required to complete device login"
    );
}

/// TestDeviceLoginFenceSurvivesARestart and TestDeviceLoginFenceUnreadableStartsFailClosed.
#[tokio::test]
async fn the_fence_survives_a_restart_and_an_unreadable_file_fails_closed() {
    let n = node(Fake::new(), None, |_| {});
    let s = begin(&n).await;
    let now = n.acct.now_ms();
    let reloaded = Flights::load(Some(n.home.clone()), now, &|_| {});
    assert!(reloaded.started(&s.device_code, now));
    let raw = String::from_utf8(std::fs::read(n.home.path(LOGIN_STARTS_FILE)).unwrap()).unwrap();
    assert!(!raw.contains("dev-code"), "only digests are kept");
    assert!(raw.starts_with("{\n  \"codes\": [\n    {\n      \"key\": \""));
    n.acct.forget_login_starts().unwrap();
    assert!(!Flights::load(Some(n.home.clone()), now, &|_| {}).started(&s.device_code, now));
    std::fs::write(n.home.path(LOGIN_STARTS_FILE), b"{not json").unwrap();
    let logged = std::sync::Mutex::new(Vec::new());
    let f = Flights::load(Some(n.home.clone()), now, &|m| {
        lock(&logged).push(m.to_owned())
    });
    assert!(!f.started(&s.device_code, now));
    assert!(lock(&logged)[0].starts_with(
        "login-starts.json unreadable, sign-ins started before this restart cannot finish"
    ));
}

/// TestDeviceLoginFenceRefusesAStartThatSpannedASignOut and
/// TestDeviceLoginFenceEndsAWaitingLoginWhoseStartSpannedASignOut.
#[tokio::test]
async fn a_start_that_spanned_a_sign_out_is_refused() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let weak = Arc::downgrade(&n.acct);
    *lock(&n.fake.start_hook) = Some(Arc::new(move || {
        if let Some(a) = weak.upgrade() {
            a.forget_login_starts().unwrap();
        }
    }));
    let ctx = n.acct.joiner.run.clone();
    for wait in [false, true] {
        let e = n
            .acct
            .account_login(&ctx, "google", "", wait)
            .await
            .unwrap_err();
        assert_eq!(e, LoginErr::Forgotten);
    }
    assert_eq!(n.fake.waits.load(Ordering::SeqCst), 0);
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 0);
}

/// TestDeviceLoginFenceRefusesACodeStartedBeforeAccountDeletion.
#[tokio::test]
async fn the_fence_refuses_a_code_started_before_account_deletion() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    let (res, err) = n
        .acct
        .delete_account_cascade(
            &n.acct.joiner.run.clone(),
            super::delete::DeleteAccountOptions {
                confirm: true,
                confirm_phrase: super::delete::DELETE_ACCOUNT_CONFIRM_PHRASE.into(),
                ..Default::default()
            },
        )
        .await;
    assert!(err.is_none(), "{res:?}");
    assert_eq!(
        done(complete(&n.acct, start_of(&s, 600)))
            .await
            .unwrap_err(),
        LoginErr::Forgotten
    );
}

/// TestDeviceLoginFenceKeepsLaterSignInsAndRestarts.
#[tokio::test]
async fn the_fence_keeps_later_sign_ins() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    begin(&n).await;
    n.acct.forget_login_starts().unwrap();
    *lock(&n.fake.start_code) = "later-code".into();
    let s = begin(&n).await;
    let now = n.acct.now_ms();
    assert!(Flights::load(Some(n.home.clone()), now, &|_| {}).started("later-code", now));
    assert!(done(complete(&n.acct, start_of(&s, 600))).await.is_ok());
}

/// TestDeviceLoginFenceWriteFailureIsReportedAndStillFences.
#[tokio::test]
async fn a_fence_write_failure_is_reported_and_still_fences() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    // A folder where the list belongs: neither the write nor the removal can succeed.
    std::fs::remove_file(n.home.path(LOGIN_STARTS_FILE)).unwrap();
    std::fs::create_dir(n.home.path(LOGIN_STARTS_FILE)).unwrap();
    std::fs::write(n.home.path(LOGIN_STARTS_FILE).join("keep"), b"x").unwrap();
    let e = n.acct.forget_login_starts().unwrap_err();
    assert!(e.starts_with("login-starts.json: "), "{e}");
    assert_eq!(
        done(complete(&n.acct, start_of(&s, 600)))
            .await
            .unwrap_err(),
        LoginErr::Forgotten
    );
}

/// A sign-out marks and cancels a flight still polling: its leader and its waiters end forgotten, and a late
/// completion of the same code cannot lead a new flight (login_flight.go:251-287).
#[tokio::test]
async fn a_sign_out_ends_a_polling_flight_and_its_waiters() {
    let n = node(Fake::gated(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    let leader = complete(&n.acct, start_of(&s, 600));
    until("the poll", || n.fake.waits.load(Ordering::SeqCst) == 1).await;
    let waiter = complete(&n.acct, start_of(&s, 600));
    // discipline-allow: test-fixed-sleep lets the waiter join the polling flight; the fence ends a code started before the sign-out either way
    tokio::time::sleep(Duration::from_millis(20)).await;
    n.acct.forget_login_starts().unwrap();
    assert_eq!(done(leader).await.unwrap_err(), LoginErr::Forgotten);
    assert_eq!(done(waiter).await.unwrap_err(), LoginErr::Forgotten);
    n.fake.release_polls();
    assert_eq!(
        done(complete(&n.acct, start_of(&s, 600)))
            .await
            .unwrap_err(),
        LoginErr::Forgotten
    );
    assert_eq!(n.fake.waits.load(Ordering::SeqCst), 1);
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 0);
}

/// Apple answers the native-exchange guidance and starts no device flow; an unknown provider is refused.
#[tokio::test]
async fn apple_and_unknown_providers() {
    let n = node(Fake::new(), None, |_| {});
    let ctx = n.acct.joiner.run.clone();
    let r = n
        .acct
        .account_login(&ctx, " Apple ", "", false)
        .await
        .unwrap();
    assert!(r.native_required);
    assert_eq!(r.provider, "apple");
    assert_eq!(n.fake.starts.load(Ordering::SeqCst), 0);
    let e = n
        .acct
        .account_login(&ctx, "myspace", "", false)
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "unsupported account provider \"myspace\"");
    let e = n
        .acct
        .account_login_complete_device_with_options(&ctx, "apple", "", Start::default(), false)
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "apple sign-in requires a native identity token exchange, not device flow"
    );
}

/// A sign-in while a deletion runs, or over an unfinished remote deletion, is refused.
#[tokio::test]
async fn a_sign_in_during_a_deletion_is_refused() {
    let n = node(Fake::new(), None, |_| {});
    n.fake.answer(Ok(token("acct-1")));
    let s = begin(&n).await;
    *lock(&n.fake.intent) = Some(crate::account::local::DeleteIntent::default());
    let e = done(complete(&n.acct, start_of(&s, 600)))
        .await
        .unwrap_err();
    assert_eq!(e, LoginErr::account_deleting());
    assert_eq!(n.fake.sets.load(Ordering::SeqCst), 0);
    n.acct.shared.deleting.store(true, Ordering::SeqCst);
    let ctx = n.acct.joiner.run.clone();
    assert_eq!(
        n.acct
            .account_login(&ctx, "google", "", false)
            .await
            .unwrap_err(),
        LoginErr::account_deleting()
    );
}
