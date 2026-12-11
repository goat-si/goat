//! Forge reads a pull request watch sweep makes (GOAT 1 / v1 PullRequestWatchReactor.ts planRead):
//! a fake scoped GitHub forge counts every fingerprint, detail, activity and capabilities request.
//! Time comes from the sweep's test clock ([crate::core::pr_watch::sweep_at]); nothing sleeps.
use super::*;
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    ForgeService, ScopedForgeBackend,
};
use crate::secrets::SecretValue;
use futures_util::future::{BoxFuture, FutureExt};

struct Source(CredentialSnapshot);
#[async_trait::async_trait]
impl CredentialSource for Source {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Counts {
    /// Items per fingerprint request.
    fingerprints: Vec<usize>,
    detail: usize,
    activity: usize,
    capabilities: usize,
}

#[derive(Default)]
struct State {
    counts: Counts,
    /// (status, remarks) per PR; a PR missing here answers null (no fingerprint).
    fingerprints: HashMap<u32, (String, String)>,
    /// Every fingerprint request fails (a transport error), so reads fall back.
    fail_fingerprints: bool,
    rate_limited_until: Option<u64>,
    /// Detail reads fail with a rate limit until this time.
    rate_limit_detail: Option<u64>,
    in_flight: usize,
    max_in_flight: usize,
}

#[derive(Clone, Default)]
struct CountingForge {
    prs: Prs,
    state: Arc<StdMutex<State>>,
}

impl CountingForge {
    fn add(&self, number: u32) {
        self.prs.add(number);
        self.set_fingerprint(number, 'a', 'b');
    }
    fn set_fingerprint(&self, number: u32, status: char, remarks: char) {
        self.state.lock().unwrap().fingerprints.insert(
            number,
            (
                status.to_string().repeat(64),
                remarks.to_string().repeat(64),
            ),
        );
    }
    fn take(&self) -> Counts {
        std::mem::take(&mut self.state.lock().unwrap().counts)
    }
}

impl ScopedForgeBackend for CountingForge {
    fn dispatch(
        &self,
        _: &crate::forge::PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_operation(
        &self,
        request: &crate::forge::PullRequestRef,
        context: &ExecutionContext,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        fence.run(|| ()).unwrap();
        let (detail, activity) = self.prs.get(request);
        let state = self.state.clone();
        let value = {
            let mut state = state.lock().unwrap();
            match context.operation {
                ForgeOperation::PullRequestSummary => ForgeRead::Summary(detail.summary),
                ForgeOperation::PullRequestDetail => {
                    state.counts.detail += 1;
                    if let Some(retry_at) = state.rate_limit_detail {
                        return Ok(async move {
                            Err(Box::new(ForgeError::RateLimited {
                                retry_at: Some(retry_at),
                            }) as ForgeBackendError)
                        }
                        .boxed());
                    }
                    state.in_flight += 1;
                    state.max_in_flight = state.max_in_flight.max(state.in_flight);
                    ForgeRead::Detail(detail)
                }
                ForgeOperation::PullRequestActivity => {
                    state.counts.activity += 1;
                    ForgeRead::Activity(activity)
                }
                _ => return Err(Box::new(ForgeError::Unavailable)),
            }
        };
        let detail_read = matches!(value, ForgeRead::Detail(_));
        Ok(async move {
            if detail_read {
                // Let the sweep start its other reads before this one answers.
                for _ in 0..8 {
                    tokio::task::yield_now().await;
                }
                state.lock().unwrap().in_flight -= 1;
            }
            Ok(value)
        }
        .boxed())
    }
    fn dispatch_pr_write(
        &self,
        _: &crate::forge::PullRequestRef,
        method: &str,
        input: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        fence.run(|| ()).unwrap();
        let mut state = self.state.lock().unwrap();
        if method == "pr.capabilities" {
            state.counts.capabilities += 1;
            return Err(Box::new(ForgeError::Unavailable));
        }
        assert_eq!(method, "pr.watch_fingerprints");
        let items = input["items"].as_array().unwrap();
        state.counts.fingerprints.push(items.len());
        if let Some(retry_at) = state.rate_limited_until {
            return Ok(async move {
                Err(Box::new(ForgeError::RateLimited {
                    retry_at: Some(retry_at),
                }) as ForgeBackendError)
            }
            .boxed());
        }
        if state.fail_fingerprints {
            return Ok(async { Err(Box::new(ForgeError::Transport) as ForgeBackendError) }.boxed());
        }
        let fingerprints: Vec<Value> = items
            .iter()
            .map(|item| {
                let number = u32::try_from(item["number"].as_u64().unwrap()).unwrap();
                state.fingerprints.get(&number).map_or(
                    Value::Null,
                    |(status, remarks)| json!({"status": status, "remarks": remarks, "updated": "c".repeat(64)}),
                )
            })
            .collect();
        Ok(async move { Ok(json!({"fingerprints": fingerprints})) }.boxed())
    }
}

async fn github_host(forge: &CountingForge) -> (Host, FakeEngine, tempfile::TempDir) {
    let credential = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        },
        SecretValue::new("fixture-secret"),
    )
    .unwrap();
    let config = crate::forge::host::ForgeHostConfig {
        service: Some(ForgeService::with_credentials(Arc::new(forge.clone()))),
        credential_source: Some(Arc::new(Source(credential))),
        ..Default::default()
    };
    make_host_with_forge(None, None, Some(config)).await
}

/// `threads` threads that each watch every PR in `numbers`.
async fn watched(
    forge: &CountingForge,
    threads: usize,
    numbers: &[u32],
) -> (Host, tempfile::TempDir) {
    for number in numbers {
        forge.add(*number);
    }
    let (host, codex, dir) = github_host(forge).await;
    let cwd = dir.path().display().to_string();
    for index in 0..threads {
        let (_tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            &format!("watch-reads-{index}"),
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;
        for number in numbers {
            watch(&host, &caller, *number).await;
        }
    }
    // Registration reads its own baseline; count only what the sweeps read.
    forge.take();
    (host, dir)
}

#[tokio::test]
async fn watchers_of_one_unchanged_pr_cost_one_fingerprint_request_per_sweep() {
    let forge = CountingForge::default();
    let (host, _dir) = watched(&forge, 3, &[7]).await;
    for _ in 0..10 {
        crate::core::pr_watch::sweep(&host).await.unwrap();
    }
    let counts = forge.take();
    assert_eq!(
        counts.fingerprints,
        vec![1; 10],
        "one batched fingerprint request per sweep for the one PR: {counts:?}"
    );
    assert_eq!(
        (counts.detail, counts.activity),
        (1, 1),
        "the three watches share one full read on the first sweep and read nothing after: {counts:?}"
    );
    assert!(counts.capabilities <= 1, "{counts:?}");
    host.shutdown().await;
}

use crate::core::pr_watch::sweep_at;

fn clock() -> impl Fn(i64) -> i64 {
    let start = chrono::Utc::now().timestamp_millis();
    move |minutes| start + minutes * 60_000
}

#[tokio::test]
async fn a_status_change_reads_detail_once_and_a_remarks_change_reads_activity() {
    let forge = CountingForge::default();
    let (host, _dir) = watched(&forge, 2, &[7]).await;
    let at = clock();
    sweep_at(&host, at(0)).await.unwrap();
    forge.take();
    forge.set_fingerprint(7, 'c', 'b');
    sweep_at(&host, at(2)).await.unwrap();
    sweep_at(&host, at(4)).await.unwrap();
    let counts = forge.take();
    assert_eq!(counts.fingerprints, vec![1, 1], "{counts:?}");
    assert_eq!(
        (counts.detail, counts.activity),
        (1, 0),
        "a status change reads detail once for both watches: {counts:?}"
    );
    forge.set_fingerprint(7, 'c', 'd');
    sweep_at(&host, at(6)).await.unwrap();
    sweep_at(&host, at(8)).await.unwrap();
    let counts = forge.take();
    assert_eq!(
        (counts.detail, counts.activity),
        (1, 1),
        "a remarks change reads activity (with its detail) once: {counts:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn thirty_minutes_without_a_remarks_change_read_activity_again() {
    let forge = CountingForge::default();
    let (host, _dir) = watched(&forge, 1, &[7]).await;
    let at = clock();
    sweep_at(&host, at(0)).await.unwrap();
    forge.take();
    for minute in [2, 10, 20, 29] {
        sweep_at(&host, at(minute)).await.unwrap();
    }
    let counts = forge.take();
    assert_eq!((counts.detail, counts.activity), (0, 0), "{counts:?}");
    sweep_at(&host, at(30)).await.unwrap();
    let counts = forge.take();
    assert_eq!((counts.detail, counts.activity), (1, 1), "{counts:?}");
    sweep_at(&host, at(32)).await.unwrap();
    let counts = forge.take();
    assert_eq!((counts.detail, counts.activity), (0, 0), "{counts:?}");
    host.shutdown().await;
}

#[tokio::test]
async fn without_a_fingerprint_running_prs_read_every_sweep_and_quiet_ones_every_ten_minutes() {
    let forge = CountingForge::default();
    // PR 7 still runs its checks; PR 8 is quiet.
    let (host, _dir) = watched(&forge, 1, &[7, 8]).await;
    forge.prs.prs.lock().unwrap().get_mut(&8).unwrap().0.checks = Some(vec![check("success")]);
    forge.state.lock().unwrap().fail_fingerprints = true;
    let at = clock();
    sweep_at(&host, at(0)).await.unwrap();
    let counts = forge.take();
    assert_eq!(counts.detail, 2, "{counts:?}");
    sweep_at(&host, at(2)).await.unwrap();
    sweep_at(&host, at(4)).await.unwrap();
    let counts = forge.take();
    assert_eq!(
        (counts.detail, counts.activity),
        (2, 2),
        "only the running PR is read: {counts:?}"
    );
    sweep_at(&host, at(10)).await.unwrap();
    let counts = forge.take();
    assert_eq!(
        (counts.detail, counts.activity),
        (2, 2),
        "the quiet PR is read again after ten minutes: {counts:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_rate_limited_fingerprint_stops_every_read_until_the_reset() {
    let forge = CountingForge::default();
    let (host, _dir) = watched(&forge, 1, &[7, 8]).await;
    let at = clock();
    sweep_at(&host, at(0)).await.unwrap();
    forge.take();
    forge.set_fingerprint(7, 'c', 'd');
    forge.state.lock().unwrap().rate_limited_until = Some(u64::try_from(at(20)).unwrap());
    sweep_at(&host, at(2)).await.unwrap();
    let counts = forge.take();
    assert_eq!(
        counts.fingerprints,
        vec![2],
        "one batched request: {counts:?}"
    );
    assert_eq!((counts.detail, counts.activity), (0, 0), "{counts:?}");
    for minute in [4, 10, 18] {
        sweep_at(&host, at(minute)).await.unwrap();
    }
    assert_eq!(
        forge.take(),
        Counts::default(),
        "nothing is asked before the reset"
    );
    forge.state.lock().unwrap().rate_limited_until = None;
    sweep_at(&host, at(20)).await.unwrap();
    let counts = forge.take();
    assert_eq!(counts.fingerprints, vec![2], "{counts:?}");
    assert_eq!((counts.detail, counts.activity), (1, 1), "{counts:?}");
    host.shutdown().await;
}

#[tokio::test]
async fn a_rate_limited_read_stops_the_sweep_and_at_most_four_prs_are_read_at_once() {
    let forge = CountingForge::default();
    let numbers: Vec<u32> = (1..=6).collect();
    let (host, _dir) = watched(&forge, 1, &numbers).await;
    let at = clock();
    sweep_at(&host, at(0)).await.unwrap();
    let counts = forge.take();
    assert_eq!(counts.fingerprints, vec![6], "{counts:?}");
    assert_eq!(counts.detail, 6, "{counts:?}");
    let max = std::mem::take(&mut forge.state.lock().unwrap().max_in_flight);
    assert_eq!(max, 4, "four pull requests are read at once");
    // Every PR changed, and the forge refuses detail reads: the sweep stops after the reads it began.
    for number in &numbers {
        forge.set_fingerprint(*number, 'c', 'b');
    }
    forge.state.lock().unwrap().rate_limit_detail = Some(u64::try_from(at(20)).unwrap());
    assert!(sweep_at(&host, at(2)).await.is_err());
    let counts = forge.take();
    assert!(
        (1..=4).contains(&counts.detail),
        "no read starts after the rate limit: {counts:?}"
    );
    sweep_at(&host, at(4)).await.unwrap();
    assert_eq!(
        forge.take(),
        Counts::default(),
        "the next sweep waits for the reset"
    );
    host.shutdown().await;
}

/// RL-C4: the PR sync asks every due thread's linked pull requests in one fingerprint batch (at
/// most ten per request) instead of one request per thread; each thread keeps its own due time.
#[tokio::test]
async fn pr_sync_sweep_asks_ten_threads_linked_prs_in_one_fingerprint_request() {
    let forge = CountingForge::default();
    let numbers: Vec<u32> = (1..=10).collect();
    for number in &numbers {
        forge.add(*number);
    }
    let (host, codex, dir) = github_host(&forge).await;
    let cwd = dir.path().display().to_string();
    for number in &numbers {
        let (tid, _caller) = start_thread_with_mode(
            &host,
            &codex,
            &format!("linked-{number}"),
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;
        let summary = fallback_pr_summary(&parse_pr_url(&url(*number)).unwrap());
        assert_eq!(summary.state, PullRequestState::Open);
        host.forge()
            .link_thread_pr(tid, dir.path().to_path_buf(), summary);
    }
    forge.take();
    host.sweep_pr_sync(false).await;
    let counts = forge.take();
    assert_eq!(
        counts.fingerprints,
        vec![10],
        "ten threads' PRs share one request: {counts:?}"
    );
    host.sweep_pr_sync(false).await;
    assert!(
        forge.take().fingerprints.is_empty(),
        "no thread is due again before its own cadence"
    );
    host.shutdown().await;
}

/// RL-C4: a watch sweep answers from a fingerprint a linked refresh fetched under the same
/// credential less than a minute ago.
#[tokio::test]
async fn pr_watch_sweep_reuses_the_fingerprint_a_linked_refresh_just_fetched() {
    let forge = CountingForge::default();
    let (host, dir) = watched(&forge, 1, &[7]).await;
    let summary = fallback_pr_summary(&parse_pr_url(&url(7)).unwrap());
    host.forge()
        .refresh_linked_summaries(
            &ThreadId::new("th-linked-only"),
            vec![(dir.path().to_path_buf(), summary)],
            false,
        )
        .await;
    assert_eq!(forge.take().fingerprints, vec![1]);
    sweep_at(&host, chrono::Utc::now().timestamp_millis())
        .await
        .unwrap();
    let counts = forge.take();
    assert!(counts.fingerprints.is_empty(), "{counts:?}");
    assert_eq!(
        (counts.detail, counts.activity),
        (1, 1),
        "the first sweep still reads the watch in full: {counts:?}"
    );
    host.shutdown().await;
}
