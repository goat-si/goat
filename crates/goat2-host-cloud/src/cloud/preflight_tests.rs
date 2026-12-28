use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::preflight::*;
use super::repos::{Repository, Target, read};
use crate::drivers::{DriverError, ProbedRepo};
use goat2_contracts::{
    CloudAgentInvalidateReasonKnown as Reason, CloudAgentProviderIdKnown as Provider,
    CloudAgentRepoAccess as Access, CloudAgentRepoTarget, CloudAgentRepoVisibility,
};
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

fn repo(name: &str) -> Repository {
    let target = CloudAgentRepoTarget {
        remote_url: Some(format!("https://github.com/acme/{name}")),
        branch: Some("main".into()),
    };
    let Target::Github(repo) = read(&target) else {
        panic!("not a GitHub remote")
    };
    repo
}

fn key(holder: &str, account: &str) -> SlotKey {
    SlotKey {
        holder: holder.into(),
        provider: Provider::Devin,
        account: account.into(),
    }
}

fn says(access: Access) -> ProbedRepo {
    ProbedRepo {
        access,
        basis: None,
        visibility: CloudAgentRepoVisibility::Private,
        action_url: None,
    }
}

/// A cache and a provider that counts its calls.
#[derive(Default)]
struct Lab {
    cache: PreflightCache,
    calls: AtomicUsize,
    generation: AtomicU64,
}

impl Lab {
    async fn ask(
        &self,
        key: &SlotKey,
        repos: &[Repository],
        refresh: bool,
        answer: Result<Access, DriverError>,
    ) -> Checked {
        self.ask_slowly(key, repos, refresh, Duration::ZERO, answer)
            .await
    }

    async fn ask_slowly(
        &self,
        key: &SlotKey,
        repos: &[Repository],
        refresh: bool,
        takes: Duration,
        answer: Result<Access, DriverError>,
    ) -> Checked {
        let deadline = Instant::now() + Duration::from_secs(20);
        let generation = || Some(self.generation.load(Ordering::SeqCst));
        let probe = |asked: Vec<Repository>| async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            // discipline-allow: test-fixed-sleep paused test clock, no real wait
            tokio::time::sleep(takes).await;
            answer.map(|access| vec![says(access); asked.len()])
        };
        self.cache
            .check(key, repos, refresh, deadline, generation, probe)
            .await
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn access(checked: &Checked) -> Vec<Access> {
    checked.repos.iter().map(|r| r.access.clone()).collect()
}

fn limited(seconds: Option<u64>) -> DriverError {
    DriverError::RateLimited {
        retry_after: seconds.map(Duration::from_secs),
        message: "slow down".into(),
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_is_kept_for_its_time() {
    let (lab, key, repos) = (Lab::default(), key("m", "a"), [repo("app")]);
    let first = lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert!(!first.cached);
    tokio::time::advance(Duration::from_secs(299)).await;
    let again = lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert!(again.cached && again.at == first.at);
    assert_eq!(lab.calls(), 1);
    tokio::time::advance(Duration::from_secs(2)).await;
    let refused = Access::ReauthOrInstallNeeded;
    lab.ask(&key, &repos, false, Ok(refused.clone())).await;
    assert_eq!(lab.calls(), 2);
    tokio::time::advance(Duration::from_secs(59)).await;
    lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert_eq!(lab.calls(), 2);
    tokio::time::advance(Duration::from_secs(2)).await;
    lab.ask(&key, &repos, false, Ok(Access::UnknownUnverified))
        .await;
    // What is not known is not kept.
    lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert_eq!(lab.calls(), 4);
}

#[tokio::test(start_paused = true)]
async fn callers_at_the_same_time_share_one_check() {
    let (lab, key, repos) = (Lab::default(), key("m", "a"), [repo("app")]);
    let second = Duration::from_secs(1);
    let ask = |refresh| lab.ask_slowly(&key, &repos, refresh, second, Ok(Access::Accessible));
    let (a, b, c) = tokio::join!(ask(false), ask(false), ask(true));
    assert_eq!(lab.calls(), 1);
    assert_eq!(access(&a), access(&b));
    assert_eq!(access(&a), access(&c));
    // One that is not certain is shared too, and asked again afterwards.
    let web = [repo("web")];
    let unsure = || lab.ask_slowly(&key, &web, false, second, Ok(Access::UnknownUnverified));
    tokio::join!(unsure(), unsure(), unsure());
    assert_eq!(lab.calls(), 2);
    unsure().await;
    assert_eq!(lab.calls(), 3);
    // A refresh after that asks again.
    ask(true).await;
    assert_eq!(lab.calls(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_check_does_not_block_the_next_one() {
    let (lab, key, repos) = (Lab::default(), key("m", "a"), [repo("app")]);
    let long = Duration::from_secs(15);
    let cut = lab.ask_slowly(&key, &repos, false, long, Ok(Access::Accessible));
    let cut = tokio::time::timeout(Duration::from_secs(1), cut).await;
    assert!(cut.is_err());
    let next = lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert_eq!(access(&next), [Access::Accessible]);
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_asks_to_wait_is_left_alone() {
    let (lab, key, repos) = (Lab::default(), key("m", "a"), [repo("app")]);
    lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    let more = [repo("app"), repo("web")];
    let told = lab.ask(&key, &more, false, Err(limited(Some(120)))).await;
    assert_eq!(told.wait, Some(Duration::from_secs(120)));
    assert_eq!(
        access(&told),
        [Access::Accessible, Access::UnknownUnverified]
    );
    // Neither a refresh nor forgetting the answers ends the wait. A refresh still shows what is known.
    let refreshed = lab.ask(&key, &repos, true, Ok(Access::Accessible)).await;
    assert_eq!(access(&refreshed), [Access::Accessible]);
    for reason in [Reason::Refresh, Reason::SignedIn, Reason::AccessRefused] {
        lab.cache.invalidate(reason, None, None);
        let waiting = lab.ask(&key, &repos, true, Ok(Access::Accessible)).await;
        assert_eq!(access(&waiting), [Access::UnknownUnverified]);
        assert!(waiting.wait.is_some());
    }
    assert_eq!(lab.calls(), 2);
    tokio::time::advance(Duration::from_secs(121)).await;
    lab.ask(&key, &repos, false, Err(limited(Some(1_000_000))))
        .await;
    let capped = lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert_eq!(capped.wait, Some(Duration::from_secs(3600)));
    assert_eq!(lab.calls(), 3);
    // Another sign-in is another caller to the provider.
    lab.generation.store(1, Ordering::SeqCst);
    let other = lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    assert_eq!(
        (access(&other), other.wait),
        (vec![Access::Accessible], None)
    );
}

#[tokio::test(start_paused = true)]
async fn failures_wait_longer_each_time() {
    let (lab, key, repos) = (Lab::default(), key("m", "a"), [repo("app")]);
    for seconds in [5, 10, 20, 40, 80, 160, 300, 300] {
        let failed = lab.ask(&key, &repos, false, Err(limited(None))).await;
        assert_eq!(failed.wait, Some(Duration::from_secs(seconds)));
        tokio::time::advance(Duration::from_secs(seconds)).await;
    }
    lab.ask(&key, &repos, false, Ok(Access::Accessible)).await;
    lab.cache.invalidate(Reason::Refresh, None, None);
    let failed = lab.ask(&key, &repos, false, Err(limited(None))).await;
    assert_eq!(failed.wait, Some(Duration::from_secs(5)));
}

#[tokio::test(start_paused = true)]
async fn each_reason_forgets_what_it_can_have_changed() {
    let lab = Lab::default();
    let (a, b) = (key("m", "a"), key("m", "b"));
    let refused = Access::ReauthOrInstallNeeded;
    let fill = || async {
        lab.cache.invalidate(Reason::Refresh, None, None);
        lab.ask(&a, &[repo("ok")], false, Ok(Access::Accessible))
            .await;
        lab.ask(&a, &[repo("no")], false, Ok(refused.clone())).await;
        lab.ask(&b, &[repo("ok")], false, Ok(Access::Accessible))
            .await;
    };
    let total = || lab.cache.sizes().iter().sum::<usize>();
    fill().await;
    assert_eq!(lab.cache.invalidate(Reason::WindowFocused, None, None), 1);
    assert_eq!(total(), 2);
    for reason in [Reason::Refresh, Reason::SignedIn, Reason::AccessRefused] {
        fill().await;
        let devin = Some(Provider::Devin);
        assert_eq!(
            lab.cache.invalidate(reason, Some(Provider::Claude), None),
            0
        );
        assert_eq!(lab.cache.invalidate(reason, devin, Some("a")), 1);
        assert_eq!(total(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_from_before_a_change_is_not_kept() {
    let repos = [repo("app")];
    for change in ["sign-in", "invalidated"] {
        let (lab, key) = (Lab::default(), key("m", "a"));
        let second = Duration::from_secs(1);
        let asked = lab.ask_slowly(&key, &repos, false, second, Ok(Access::Accessible));
        let changed = async {
            // discipline-allow: test-fixed-sleep paused test clock, no real wait
            tokio::time::sleep(second / 2).await;
            if change == "sign-in" {
                lab.generation.store(9, Ordering::SeqCst);
            } else {
                lab.cache.invalidate(Reason::AccessRefused, None, None);
            }
        };
        let (told, ()) = tokio::join!(asked, changed);
        assert_eq!(access(&told), [Access::Accessible], "{change}");
        assert_eq!(lab.cache.sizes(), [0], "{change}");
    }
}

#[tokio::test(start_paused = true)]
async fn accounts_machines_and_branches_never_share_an_answer() {
    let lab = Lab::default();
    let mut other_branch = repo("app");
    other_branch.branch = Some("dev".into());
    for (key, repo) in [
        (key("m", "a"), repo("app")),
        (key("m", "b"), repo("app")),
        (key("n", "a"), repo("app")),
        (key("m", "a"), other_branch),
    ] {
        let told = lab.ask(&key, &[repo], false, Ok(Access::Accessible)).await;
        assert!(!told.cached);
    }
    assert_eq!(lab.calls(), 4);
}

#[tokio::test(start_paused = true)]
async fn an_account_that_is_refused_reaches_nothing() {
    let (lab, key) = (Lab::default(), key("m", "a"));
    let repos = [repo("app"), repo("web")];
    lab.ask(&key, &[repo("old")], false, Ok(Access::Accessible))
        .await;
    let refused = DriverError::AccessRefused("no".into());
    let told = lab.ask(&key, &repos, false, Err(refused)).await;
    assert_eq!(access(&told), vec![Access::ReauthOrInstallNeeded; 2]);
    assert_eq!(told.wait, None);
    // What it reached before no longer holds.
    assert_eq!(lab.cache.sizes(), [2]);
}

#[tokio::test(start_paused = true)]
async fn the_cache_stays_bounded() {
    let lab = Lab::default();
    let one = key("m", "a");
    let many: Vec<_> = (0..300).map(|n| repo(&format!("r{n}"))).collect();
    lab.ask(&one, &many, false, Ok(Access::Accessible)).await;
    assert_eq!(lab.cache.sizes(), [256]);
    for n in 0..100 {
        let key = key("m", &format!("a{n}"));
        lab.ask(&key, &[repo("app")], false, Ok(Access::Accessible))
            .await;
    }
    assert_eq!(lab.cache.sizes().len(), 64);
}

/// A start runs without holding its slot, so other accounts can push it out. The slot that comes back belongs to a later sign-in.
#[tokio::test(start_paused = true)]
async fn models_of_a_call_are_not_kept_in_a_slot_that_was_made_anew() {
    let lab = Lab::default();
    let key = |n: usize| key("m", &format!("a{n}"));
    let models = || {
        let model = json!({ "id": "old", "efforts": [] });
        vec![serde_json::from_value::<goat2_contracts::CloudAgentModel>(model).unwrap()]
    };
    let kept = lab.cache.mark(&key(0), None);
    lab.cache.learn(&key(0), kept, models());
    assert_eq!(lab.cache.models(&key(0), None), models());

    let mark = lab.cache.mark(&key(0), None);
    for n in 1..=64 {
        tokio::time::advance(Duration::from_millis(1)).await;
        lab.cache.mark(&key(n), None);
    }
    lab.cache.invalidate(Reason::SignedIn, None, None);
    lab.cache.mark(&key(0), None);
    lab.cache.learn(&key(0), mark, models());
    assert_eq!(lab.cache.models(&key(0), None), []);
}
