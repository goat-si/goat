//! Redeeming an earned limit reset ([Providers::consume_reset_credit]) on the stand-in driver of the sign-in tests.

use goat2_engine_api::ConsumeResetCreditOutcome as Outcome;

use super::*;

/// personal is signed in, used up and has a reset, and the host knows that its quota is over.
async fn used_up() -> Fixture {
    let f = fixture(CODEX);
    *f.driver.used.lock().unwrap() = Some(100.0);
    f.signed_in("personal", ANA).await;
    let now = goat2_engine_api::now_ms();
    let signal =
        goat2_engine_api::AccountSignal::from_error(None, &["usageLimitExceeded"], None, now);
    let verdict = account_health::classify(CODEX, None, &signal.unwrap(), now).unwrap();
    let mut state = f.providers().state.lock().unwrap();
    state.health.record(CODEX, "personal", verdict, now);
    drop(state);
    assert!(!open(&f));
    f
}

fn open(f: &Fixture) -> bool {
    let own = f.providers().instance("personal").unwrap();
    let auth = f.row("personal").unwrap();
    let state = f.providers().state.lock().unwrap();
    let settings = f.settings.get();
    let health = f
        .providers()
        .health_in(&state, &settings, &own, &auth, None);
    health.status == goat2_contracts::AccountHealthStatus::Open
}

fn used(f: &Fixture) -> f64 {
    f.providers().latest_usage("personal").unwrap().windows[0].used_percent
}

fn account_key(account: &str) -> String {
    let identity = goat2_contracts::usage_account_identity(CODEX, Some(account), Some(account));
    identity.unwrap().key
}

async fn redeem(f: &Fixture, id: &str, key: &str) -> Result<Outcome, ProviderRefusal> {
    redeem_credit(f, id, key, Some("credit-1")).await
}

async fn redeem_credit(
    f: &Fixture,
    id: &str,
    key: &str,
    credit: Option<&str>,
) -> Result<Outcome, ProviderRefusal> {
    let (account, credit) = (account_key(ANA), credit.map(str::to_owned));
    f.providers()
        .consume_reset_credit(&f.host, id, &account, credit, key.to_owned())
        .await
}

fn lost() -> Result<Outcome, EngineError> {
    Err(EngineError::Transport("no answer".into()))
}

fn keys(f: &Fixture) -> Vec<String> {
    let redeemed = f.driver.redeemed.lock().unwrap();
    let keys = redeemed.iter().map(|(_, req)| req.idempotency_key.clone());
    keys.collect()
}

#[tokio::test]
async fn a_used_reset_opens_the_account_again_at_once() {
    for outcome in [Outcome::Reset, Outcome::AlreadyRedeemed] {
        let f = used_up().await;
        *f.driver.reset_answers.lock().unwrap() = vec![Ok(outcome)];
        assert_eq!(redeem(&f, "personal", "attempt").await, Ok(outcome));
        eventually("the limits are read again", || used(&f) == 0.0).await;
        assert!(open(&f), "{outcome:?}");
        let redeemed = f.driver.redeemed.lock().unwrap();
        let (id, req) = &redeemed[0];
        assert_eq!(id, "personal");
        assert_eq!(req.credit_id.as_deref(), Some("credit-1"));
        assert_eq!(req.idempotency_key, "attempt");
        assert_eq!(req.expected_account_id.as_deref(), Some(ANA));
    }
}

#[tokio::test]
async fn an_answer_that_changed_nothing_starts_no_check() {
    for outcome in [Outcome::NothingToReset, Outcome::NoCredit] {
        let f = used_up().await;
        let checks = f.driver.probes_of("personal");
        *f.driver.reset_answers.lock().unwrap() = vec![Ok(outcome)];
        assert_eq!(redeem(&f, "personal", "attempt").await, Ok(outcome));
        tokio::task::yield_now().await;
        assert_eq!(f.driver.probes_of("personal"), checks);
        assert!(!open(&f));
    }
}

/// The provider may have used the reset although its answer was lost, so the next try is the same attempt.
#[tokio::test]
async fn an_attempt_without_an_answer_keeps_its_key_until_it_has_one() {
    let f = used_up().await;
    *f.driver.reset_answers.lock().unwrap() = vec![lost(), Ok(Outcome::AlreadyRedeemed)];
    let error = redeem(&f, "personal", "first").await.unwrap_err();
    assert!(matches!(error, ProviderRefusal::Internal(_)), "{error:?}");
    assert_eq!(
        redeem(&f, "personal", "second").await,
        Ok(Outcome::AlreadyRedeemed)
    );
    redeem(&f, "personal", "third").await.unwrap();
    assert_eq!(keys(&f), ["first", "first", "third"]);
}

#[tokio::test]
async fn an_unknown_or_disabled_instance_reaches_no_driver() {
    let f = used_up().await;
    let error = redeem(&f, "nobody", "a").await.unwrap_err();
    assert!(matches!(error, ProviderRefusal::NotFound(_)), "{error:?}");
    f.instance("personal", |i| i.enabled = false);
    let error = redeem(&f, "personal", "b").await.unwrap_err();
    assert!(
        matches!(error, ProviderRefusal::NotAvailable(_)),
        "{error:?}"
    );
    assert!(keys(&f).is_empty());
}

#[tokio::test]
async fn a_refusal_is_told_apart_from_an_unsupported_provider() {
    let f = used_up().await;
    *f.driver.reset_answers.lock().unwrap() = vec![
        Err(EngineError::Unsupported("x".into())),
        Err(EngineError::NotAllowed(
            "Signed in to another account.".into(),
        )),
    ];
    let error = redeem(&f, "personal", "a").await.unwrap_err();
    assert!(
        matches!(error, ProviderRefusal::NotAvailable(_)),
        "{error:?}"
    );
    let error = redeem(&f, "personal", "b").await.unwrap_err();
    let refused = ProviderRefusal::NotAllowed("Signed in to another account.".into());
    assert_eq!(error, refused);
    assert_eq!(
        keys(&f),
        ["a", "b"],
        "nothing was sent, so each is a new attempt"
    );
}

/// The limits read after a lost answer can offer another reset. The open attempt is still the one to end first.
#[tokio::test]
async fn a_repeat_asks_for_the_reset_of_the_open_attempt() {
    let f = used_up().await;
    *f.driver.reset_answers.lock().unwrap() = vec![lost()];
    redeem_credit(&f, "personal", "first", None)
        .await
        .unwrap_err();
    redeem(&f, "personal", "second").await.unwrap();
    let redeemed = f.driver.redeemed.lock().unwrap();
    assert_eq!(redeemed[0].1, redeemed[1].1);
}

#[tokio::test]
async fn an_open_attempt_outlives_a_refusal_and_a_restart_of_the_host() {
    let mut f = used_up().await;
    let refused = Err(EngineError::NotAllowed("Not now.".into()));
    *f.driver.reset_answers.lock().unwrap() = vec![lost(), refused];
    redeem(&f, "personal", "first").await.unwrap_err();
    redeem(&f, "personal", "second").await.unwrap_err();

    let driver: Arc<dyn EngineFactory> = f.driver.clone();
    let restarted = Providers::open(f.dir.path(), [(CODEX.to_owned(), driver)].into());
    restarted.attach_settings_store(Arc::clone(&f.settings));
    let instance = f.providers().instance("personal").unwrap();
    restarted.state.lock().unwrap().instances.push(instance);
    f.host.providers = Arc::new(restarted);
    f.refresh("personal").await;

    redeem(&f, "personal", "third").await.unwrap();
    redeem(&f, "personal", "fourth").await.unwrap();
    assert_eq!(keys(&f), ["first", "first", "first", "fourth"]);
}

#[tokio::test]
async fn a_reset_confirmed_on_one_account_is_not_used_on_the_next() {
    let f = used_up().await;
    f.signed_in("personal", BEA).await;
    let error = redeem(&f, "personal", "a").await.unwrap_err();
    assert!(matches!(error, ProviderRefusal::NotAllowed(_)), "{error:?}");
    // One the provider does not name is no account to confirm on.
    f.signed_in("work", "").await;
    let error = redeem(&f, "work", "b").await.unwrap_err();
    assert!(matches!(error, ProviderRefusal::NotAllowed(_)), "{error:?}");
    assert!(keys(&f).is_empty());
}

#[tokio::test]
async fn nothing_is_sent_when_the_attempt_cannot_be_saved() {
    let f = used_up().await;
    std::fs::write(f.dir.path().join("open-reset-redemptions.json"), "[").unwrap();
    let error = redeem(&f, "personal", "a").await.unwrap_err();
    assert!(matches!(error, ProviderRefusal::Internal(_)), "{error:?}");
    assert!(keys(&f).is_empty());
}

/// The account key also holds the email. The provider knows the account by its id alone.
#[tokio::test]
async fn an_open_attempt_outlives_a_new_email_of_the_account() {
    let f = used_up().await;
    *f.driver.reset_answers.lock().unwrap() = vec![lost()];
    for (email, key) in [(ANA, "first"), ("ana@new.example", "second")] {
        f.signed_in("personal", &format!("{email}#acct-1")).await;
        let identity = goat2_contracts::usage_account_identity(CODEX, Some(email), Some("acct-1"));
        let account = identity.unwrap().key;
        let providers = f.providers();
        let answer =
            providers.consume_reset_credit(&f.host, "personal", &account, None, key.into());
        assert_eq!(answer.await.is_ok(), key == "second");
    }
    assert_eq!(keys(&f), ["first", "first"]);
}
