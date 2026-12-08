//! Request counts for open pull request surfaces (RL-C5). Every subscriber of one pull request
//! under one credential identity shares one poll; each poll asks GitHub's batched watch
//! fingerprint first and reads full detail only when it changed, when the surface is new or was
//! invalidated (explicit refresh, write, push), or at the 10-minute reconcile. The tests run on a
//! paused tokio clock, the read cache included, so the minutes below are simulated.
//!
//! T3 Code @ e4cf750abd sets the cost bar: its PR detail query goes stale after 60 s and refreshes
//! on scoped refresh signals (`packages/client-runtime/src/state/pullRequests.ts:1604-1605`), linked
//! summaries refresh every 60 s (`:1426-1427`), the server caches detail 60 s and checks 15 s
//! (`apps/server/src/pullRequest/PullRequestService.ts:137`, `:141`), and only its watch reactor
//! asks a fingerprint before reading (`apps/server/src/orchestration-v2/PullRequestWatchReactor.ts:624`).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt};
use goat2_contracts::{PullRequestChecksState, PullRequestState, PullRequestSummary};
use serde_json::{Value, json};

use super::{ForgeHost, ForgeHostConfig, PrSurfaceSubscription};
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::forge::protocol::{PullRequestActivity, PullRequestDetail};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackend, ForgeBackendError, ForgeError, ForgeOperation,
    ForgeRead, ForgeService, PullRequestRef, ScopedForgeBackend,
};
use crate::secrets::SecretValue;

#[derive(Default)]
struct Book {
    /// (account, number) -> full detail reads.
    details: HashMap<(String, u32), usize>,
    /// (account, numbers) of each fingerprint request.
    fingerprints: Vec<(String, Vec<u32>)>,
    /// A per-PR revision bumped to simulate a change on GitHub (title and fingerprint follow it).
    revision: HashMap<u32, u32>,
    checks: HashMap<u32, PullRequestChecksState>,
    state: HashMap<u32, PullRequestState>,
    /// Runs once inside the next detail read (a credential rotating mid-read).
    on_detail: Option<Box<dyn FnOnce() + Send>>,
    /// Simulated time each detail read of a PR takes.
    read_delay: HashMap<u32, Duration>,
    /// Simulated time the next fingerprint request takes.
    fingerprint_delay: Option<Duration>,
}

#[derive(Clone, Default)]
struct Forge(Arc<Mutex<Book>>);

impl Forge {
    fn details(&self) -> usize {
        self.0.lock().unwrap().details.values().sum()
    }
    fn details_for(&self, account: &str, number: u32) -> usize {
        let book = self.0.lock().unwrap();
        book.details
            .get(&(account.to_owned(), number))
            .copied()
            .unwrap_or(0)
    }
    fn fingerprint_requests(&self) -> usize {
        self.0.lock().unwrap().fingerprints.len()
    }
    fn fingerprints(&self) -> Vec<(String, Vec<u32>)> {
        self.0.lock().unwrap().fingerprints.clone()
    }
    fn change(&self, number: u32) {
        *self.0.lock().unwrap().revision.entry(number).or_default() += 1;
    }
    fn set_checks(&self, number: u32, checks: PullRequestChecksState) {
        self.0.lock().unwrap().checks.insert(number, checks);
    }
    fn set_state(&self, number: u32, state: PullRequestState) {
        self.0.lock().unwrap().state.insert(number, state);
    }
    fn slow_reads(&self, number: u32, delay: Duration) {
        self.0.lock().unwrap().read_delay.insert(number, delay);
    }
    fn slow_next_fingerprints(&self, delay: Duration) {
        self.0.lock().unwrap().fingerprint_delay = Some(delay);
    }
    fn during_next_detail(&self, hook: impl FnOnce() + Send + 'static) {
        self.0.lock().unwrap().on_detail = Some(Box::new(hook));
    }
    /// The PR as GitHub has it now: (revision, checks, state).
    fn now(&self, number: u32) -> (u32, Option<PullRequestChecksState>, PullRequestState) {
        let book = self.0.lock().unwrap();
        (
            book.revision.get(&number).copied().unwrap_or(0),
            book.checks.get(&number).cloned(),
            book.state
                .get(&number)
                .cloned()
                .unwrap_or(PullRequestState::Open),
        )
    }
    fn detail(&self, number: u32) -> PullRequestDetail {
        let (revision, checks, state) = self.now(number);
        PullRequestDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            summary: summary(number, revision, checks, state),
            body: None,
            head_sha: Some("abc".into()),
            reviewers: None,
            checks: None,
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
        }
    }
    /// A 64-hex digest that moves with everything the fake PR has.
    fn digest(&self, number: u32) -> String {
        let (revision, checks, state) = self.now(number);
        let checks = match checks {
            None => 0,
            Some(PullRequestChecksState::Pending) => 1,
            Some(_) => 2,
        };
        let state = match state {
            PullRequestState::Open => 0,
            _ => 1,
        };
        format!("{:064x}", u64::from(revision) * 100 + checks * 10 + state)
    }
}

fn summary(
    number: u32,
    revision: u32,
    checks: Option<PullRequestChecksState>,
    state: PullRequestState,
) -> PullRequestSummary {
    PullRequestSummary {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
        url: format!("https://github.com/owner/repo/pull/{number}"),
        state,
        title: format!("PR {number} r{revision}"),
        head_branch: format!("feat/{number}"),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some("2026-12-08T10:00:00Z".into()),
        synced_at: "2026-12-08T10:00:00Z".into(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: checks,
        mergeability: None,
        rebase_required: None,
        labels: None,
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
    }
}

impl ScopedForgeBackend for Forge {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        if context.operation != ForgeOperation::PullRequestDetail {
            return Err(Box::new(ForgeError::Unavailable));
        }
        fence.run(|| ()).unwrap();
        let number = request.number.get();
        let account = identity.account().unwrap_or_default().to_owned();
        let (hook, delay) = {
            let mut book = self.0.lock().unwrap();
            *book.details.entry((account.clone(), number)).or_default() += 1;
            (book.on_detail.take(), book.read_delay.get(&number).copied())
        };
        if let Some(hook) = hook {
            hook();
        }
        // The body names the account the detail was read under.
        let mut detail = self.detail(number);
        detail.body = Some(account);
        let read = ForgeRead::Detail(detail);
        Ok(async move {
            if let Some(delay) = delay {
                // discipline-allow: test-fixed-sleep paused tokio clock: a slow read in simulated time
                tokio::time::sleep(delay).await;
            }
            Ok(read)
        }
        .boxed())
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        input: &Value,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method != "pr.watch_fingerprints" {
            return Err(Box::new(ForgeError::Unavailable));
        }
        fence.run(|| ()).unwrap();
        let mut numbers: Vec<u32> = input["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| u32::try_from(item["number"].as_u64().unwrap()).unwrap())
            .collect();
        let fingerprints: Vec<Value> = numbers
            .iter()
            .map(|number| {
                let digest = self.digest(*number);
                json!({"status": digest, "remarks": "b".repeat(64), "updated": digest})
            })
            .collect();
        numbers.sort_unstable();
        let account = identity.account().unwrap_or_default().to_owned();
        let delay = {
            let mut book = self.0.lock().unwrap();
            book.fingerprints.push((account, numbers));
            book.fingerprint_delay.take()
        };
        Ok(async move {
            if let Some(delay) = delay {
                // discipline-allow: test-fixed-sleep paused tokio clock: a slow request in simulated time
                tokio::time::sleep(delay).await;
            }
            Ok(json!({"fingerprints": fingerprints}))
        }
        .boxed())
    }
}

/// The signed-in GitHub account, switchable to simulate a second credential identity.
struct Login(Mutex<CredentialSnapshot>);
impl Login {
    fn new(account: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(snapshot(account))))
    }
    fn switch(&self, account: &str) {
        *self.0.lock().unwrap() = snapshot(account);
    }
}
#[async_trait::async_trait]
impl CredentialSource for Login {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.lock().unwrap().clone())
    }
}
fn snapshot(account: &str) -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some(account.into()),
            secret_kind: None,
        },
        SecretValue::new(format!("fixture-secret-{account}")),
    )
    .unwrap()
}

fn scratch() -> tempfile::TempDir {
    let path = crate::forge::test_home().join(".cache/goat2/scratch/forge");
    std::fs::create_dir_all(&path).unwrap();
    tempfile::Builder::new()
        .prefix("surface-polls-")
        .tempdir_in(path)
        .unwrap()
}

/// A host with the default cadence (open 60 s, pending checks 15 s, merged 10 min).
fn github(dir: &std::path::Path, forge: &Forge, login: Arc<Login>) -> Arc<ForgeHost> {
    ForgeHost::open(
        dir.to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(Arc::new(forge.clone())).on_tokio_clock()),
            credential_source: Some(login),
            ..Default::default()
        }),
        None,
    )
}

fn pr(dir: &std::path::Path, number: u32) -> PullRequestRef {
    PullRequestRef {
        cwd: dir.to_path_buf(),
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
    }
}

/// Let simulated time pass; every timer due in between fires in order.
async fn elapse(seconds: u64) {
    // discipline-allow: test-fixed-sleep paused tokio clock: simulated time, no real wait
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

/// The subscriber's next detail (fails the test after 5 simulated seconds without one).
async fn next_detail(sub: &mut PrSurfaceSubscription) -> goat2_contracts::PullRequestDetail {
    tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .expect("a detail within 5 s")
        .expect("surface still served")
        .expect("detail read")
}

async fn subscribe(forge: &Arc<ForgeHost>, request: PullRequestRef) -> PrSurfaceSubscription {
    forge.subscribe_pr_surface(request).await.unwrap()
}

#[tokio::test(start_paused = true)]
async fn two_clients_on_an_unchanged_pr_poll_fingerprints_only_until_the_reconcile() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut desktop = subscribe(&host, pr(dir.path(), 1)).await;
    let mut phone = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(next_detail(&mut desktop).await.summary.title, "PR 1 r0");
    assert_eq!(next_detail(&mut phone).await.summary.title, "PR 1 r0");
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        (1, 1),
        "one fingerprint and one detail read paint both clients"
    );
    assert_eq!(host.active_surface_count(), 1, "one shared lease");

    elapse(570).await;
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        (10, 1),
        "9.5 unchanged minutes: one fingerprint request a minute, no detail read"
    );
    elapse(60).await;
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        (11, 2),
        "the 10-minute reconcile reads detail once for both clients"
    );
}

#[tokio::test(start_paused = true)]
async fn a_changed_fingerprint_reads_detail_exactly_once_for_every_client() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut desktop = subscribe(&host, pr(dir.path(), 1)).await;
    let mut web = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut desktop).await;
    next_detail(&mut web).await;

    forge.change(1);
    elapse(61).await;
    assert_eq!(forge.details(), 2, "one read for the change");
    assert_eq!(next_detail(&mut desktop).await.summary.title, "PR 1 r1");
    assert_eq!(next_detail(&mut web).await.summary.title, "PR 1 r1");
    elapse(120).await;
    assert_eq!(forge.details(), 2, "unchanged again: no further read");
}

#[tokio::test(start_paused = true)]
async fn five_subscribed_prs_share_one_fingerprint_request_per_tick() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut subs = Vec::new();
    for number in 1..=5 {
        subs.push(subscribe(&host, pr(dir.path(), number)).await);
    }
    for sub in &mut subs {
        next_detail(sub).await;
    }
    assert_eq!(forge.details(), 5);
    assert_eq!(
        forge.fingerprints(),
        vec![("a".to_owned(), vec![1, 2, 3, 4, 5])],
        "the first poll asks all five in one request"
    );
    elapse(330).await;
    assert_eq!(
        forge.fingerprints(),
        vec![("a".to_owned(), vec![1, 2, 3, 4, 5]); 6],
        "one request per minute for all five"
    );
    assert_eq!(forge.details(), 5);
}

#[tokio::test(start_paused = true)]
async fn the_last_unsubscribe_stops_every_read() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut desktop = subscribe(&host, pr(dir.path(), 1)).await;
    let mut phone = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut desktop).await;
    next_detail(&mut phone).await;
    drop(desktop);
    elapse(130).await;
    assert_eq!(
        forge.fingerprint_requests(),
        3,
        "the phone keeps the poll going"
    );
    drop(phone);
    let before = (forge.fingerprint_requests(), forge.details());
    elapse(1800).await;
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        before,
        "no request after the last subscriber left"
    );
    assert_eq!(host.active_surface_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn two_credential_identities_never_share_a_poll_or_its_held_detail() {
    let dir = scratch();
    let forge = Forge::default();
    let login = Login::new("a");
    let host = github(dir.path(), &forge, login.clone());
    let mut first = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut first).await;
    assert_eq!(forge.details_for("a", 1), 1);

    login.switch("b");
    let mut second = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut second).await;
    assert_eq!(
        forge.details_for("b", 1),
        1,
        "the second identity reads for itself and is not painted from the first one's detail"
    );
    assert_eq!(host.active_surface_count(), 2, "one lease per identity");
}

#[tokio::test(start_paused = true)]
async fn explicit_refresh_forces_one_read_and_no_confirming_reread() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut desktop = subscribe(&host, pr(dir.path(), 1)).await;
    let mut web = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut desktop).await;
    next_detail(&mut web).await;

    forge.change(1);
    host.invalidate_pr(&pr(dir.path(), 1));
    assert_eq!(next_detail(&mut desktop).await.summary.title, "PR 1 r1");
    assert_eq!(next_detail(&mut web).await.summary.title, "PR 1 r1");
    assert_eq!(forge.details(), 2, "one forced read");
    elapse(150).await;
    assert_eq!(
        forge.details(),
        2,
        "the next polls find the refreshed fingerprint unchanged"
    );
}

#[tokio::test(start_paused = true)]
async fn pending_checks_poll_every_15_seconds_and_a_finished_run_reads_once() {
    let dir = scratch();
    let forge = Forge::default();
    forge.set_checks(1, PullRequestChecksState::Pending);
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut sub = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(
        next_detail(&mut sub).await.summary.checks_state,
        Some(PullRequestChecksState::Pending)
    );
    elapse(50).await;
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        (4, 1),
        "fingerprints at 0, 15, 30 and 45 s; no detail read"
    );

    forge.set_checks(1, PullRequestChecksState::Passing);
    elapse(15).await;
    assert_eq!(forge.details(), 2, "the finished run reads detail once");
    assert_eq!(
        next_detail(&mut sub).await.summary.checks_state,
        Some(PullRequestChecksState::Passing)
    );
    elapse(60).await;
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        (6, 2),
        "settled checks fall back to the one-minute cadence"
    );
}

#[tokio::test(start_paused = true)]
async fn a_merged_pr_polls_its_fingerprint_every_10_minutes_and_never_reconciles() {
    let dir = scratch();
    let forge = Forge::default();
    forge.set_state(1, PullRequestState::Merged);
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut sub = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut sub).await;
    elapse(1830).await;
    assert_eq!(
        (forge.fingerprint_requests(), forge.details()),
        (4, 1),
        "30 minutes merged: three slow fingerprints, no detail read"
    );
}

/// A forge without fingerprints (the credential-free fake service stands in for one) keeps its
/// bounded cadence read, shared by every subscriber.
#[tokio::test(start_paused = true)]
async fn a_forge_without_fingerprints_keeps_one_shared_cadence_read() {
    #[derive(Default)]
    struct Plain(Mutex<usize>);
    #[async_trait::async_trait]
    impl ForgeBackend for Plain {
        async fn read_pull_request(
            &self,
            _: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Err(Box::new(ForgeError::Unavailable))
        }
        async fn read_detail(
            &self,
            request: &PullRequestRef,
        ) -> Result<PullRequestDetail, ForgeBackendError> {
            *self.0.lock().unwrap() += 1;
            Ok(Forge::default().detail(request.number.get()))
        }
        async fn read_activity(
            &self,
            _: &PullRequestRef,
        ) -> Result<PullRequestActivity, ForgeBackendError> {
            Err(Box::new(ForgeError::Unavailable))
        }
    }
    let dir = scratch();
    let plain = Arc::new(Plain::default());
    let host = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(plain.clone()).on_tokio_clock()),
            ..Default::default()
        }),
        None,
    );
    let mut desktop = subscribe(&host, pr(dir.path(), 1)).await;
    let mut phone = subscribe(&host, pr(dir.path(), 1)).await;
    next_detail(&mut desktop).await;
    next_detail(&mut phone).await;
    elapse(330).await;
    assert_eq!(
        *plain.0.lock().unwrap(),
        6,
        "one read a minute (0 to 300 s) for both subscribers"
    );
    drop((desktop, phone));
    elapse(600).await;
    assert_eq!(*plain.0.lock().unwrap(), 6);
}

/// The account a detail was read under (the fake forge writes it into the body).
fn account_of(detail: &goat2_contracts::PullRequestDetail) -> String {
    detail.body.clone().unwrap_or_default()
}

#[tokio::test(start_paused = true)]
async fn a_rotation_a_b_a_never_paints_one_identity_with_the_other_ones_held_detail() {
    let dir = scratch();
    let forge = Forge::default();
    let login = Login::new("a");
    let host = github(dir.path(), &forge, login.clone());
    let mut first = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(account_of(&next_detail(&mut first).await), "a");

    login.switch("b");
    elapse(61).await;
    assert_eq!(
        forge.details_for("b", 1),
        1,
        "the group's lease now reads as b"
    );
    assert_eq!(account_of(&next_detail(&mut first).await), "b");

    login.switch("a");
    let mut second = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(
        account_of(&next_detail(&mut second).await),
        "a",
        "a subscriber joining as a is never painted with b's held detail"
    );
    assert_eq!(forge.details_for("a", 1), 2, "a reads for itself");

    elapse(61).await;
    login.switch("b");
    let mut third = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(
        account_of(&next_detail(&mut third).await),
        "b",
        "back to b: a b subscriber is never painted with a's held detail"
    );
    assert_eq!(forge.details_for("b", 1), 2, "b reads for itself");
}

#[tokio::test(start_paused = true)]
async fn a_rotation_before_the_first_read_never_leaves_the_other_identity_in_the_group() {
    let dir = scratch();
    let forge = Forge::default();
    let login = Login::new("a");
    let host = github(dir.path(), &forge, login.clone());
    // The surface's scope is read as a; the credential is b by the time the poll reads.
    let mut first = subscribe(&host, pr(dir.path(), 1)).await;
    login.switch("b");
    assert_eq!(account_of(&next_detail(&mut first).await), "b");

    login.switch("a");
    let mut second = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(
        account_of(&next_detail(&mut second).await),
        "a",
        "a subscriber joining as a is never painted with b's detail"
    );
    assert_eq!(forge.details_for("a", 1), 1);
}

#[tokio::test(start_paused = true)]
async fn a_rotation_during_a_read_is_retried_under_the_new_identity_and_never_shared() {
    let dir = scratch();
    let forge = Forge::default();
    let login = Login::new("a");
    let host = github(dir.path(), &forge, login.clone());
    let rotate = login.clone();
    forge.during_next_detail(move || rotate.switch("b"));
    let mut first = subscribe(&host, pr(dir.path(), 1)).await;
    let got = tokio::time::timeout(Duration::from_secs(5), first.next())
        .await
        .expect("a detail within 5 s")
        .expect("surface still served");
    let detail = got.unwrap_or_else(|error| {
        panic!("a rotation mid-read is retried, never shown as an error: {error:?}")
    });
    assert_eq!(account_of(&detail), "b", "the retry reads as b");

    login.switch("a");
    let mut second = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(
        account_of(&next_detail(&mut second).await),
        "a",
        "a subscriber joining as a is never painted with b's detail"
    );
}

/// A change that lands after a client's cached read but before the surface opens: the open may
/// paint the cached read, but the newer fingerprint must not become its baseline, or the change
/// would stay hidden until the reconcile (forever for a merged pull request).
#[tokio::test(start_paused = true)]
async fn a_change_after_a_cached_read_is_never_hidden_behind_a_newer_baseline() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    let lease = host.open_pr_surface(pr(dir.path(), 1)).await.unwrap();
    assert_eq!(lease.read_detail().await.unwrap().summary.title, "PR 1 r0");
    drop(lease);
    elapse(5).await;
    forge.change(1);

    let mut sub = subscribe(&host, pr(dir.path(), 1)).await;
    assert_eq!(next_detail(&mut sub).await.summary.title, "PR 1 r0");
    assert_eq!(
        forge.details(),
        1,
        "the open reuses the client's 5-s-old read"
    );
    elapse(61).await;
    assert_eq!(
        next_detail(&mut sub).await.summary.title,
        "PR 1 r1",
        "the next poll reads the change"
    );
    assert_eq!(forge.details(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_slow_read_never_holds_up_other_pull_requests() {
    let dir = scratch();
    let forge = Forge::default();
    forge.slow_reads(1, Duration::from_secs(300));
    let host = github(dir.path(), &forge, Login::new("a"));
    let mut slow = subscribe(&host, pr(dir.path(), 1)).await;
    let mut fast = subscribe(&host, pr(dir.path(), 2)).await;
    assert_eq!(
        next_detail(&mut fast).await.summary.title,
        "PR 2 r0",
        "PR 2 paints while PR 1's read is still running"
    );
    forge.change(2);
    elapse(61).await;
    assert_eq!(
        next_detail(&mut fast).await.summary.title,
        "PR 2 r1",
        "PR 2 keeps its cadence while PR 1's read is still running"
    );
    assert_eq!(
        forge.details_for("a", 1),
        1,
        "PR 1 is not read again while its read is in flight"
    );
    elapse(240).await;
    assert_eq!(next_detail(&mut slow).await.summary.title, "PR 1 r0");
}

#[tokio::test(start_paused = true)]
async fn the_last_unsubscribe_stops_waiting_on_a_fingerprint_request() {
    let dir = scratch();
    let forge = Forge::default();
    let host = github(dir.path(), &forge, Login::new("a"));
    forge.slow_next_fingerprints(Duration::from_secs(300));
    let gone = subscribe(&host, pr(dir.path(), 1)).await;
    elapse(1).await;
    assert_eq!(forge.fingerprint_requests(), 1);
    drop(gone);
    let mut next = subscribe(&host, pr(dir.path(), 2)).await;
    assert_eq!(
        next_detail(&mut next).await.summary.title,
        "PR 2 r0",
        "a new surface is not held up by the abandoned request"
    );
    assert_eq!(
        forge.details_for("a", 1),
        0,
        "the closed surface is never read"
    );
}
