use super::*;
use std::{
    collections::VecDeque,
    io,
    sync::atomic::{AtomicU64, Ordering},
};

use futures_util::{join, poll};
use tokio::sync::Semaphore;

#[path = "pr_reads_tests.rs"]
mod pr_reads_tests;

struct FakeClock {
    base: Instant,
    seconds: AtomicU64,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            seconds: AtomicU64::new(0),
        }
    }

    fn advance(&self, seconds: u64) {
        self.seconds.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.base + Duration::from_secs(self.seconds.load(Ordering::SeqCst))
    }
}

struct Reply {
    title: &'static str,
    state: PullRequestState,
    failure: bool,
    gate: Option<Arc<Semaphore>>,
}

impl Reply {
    fn success(title: &'static str, state: PullRequestState) -> Self {
        Self {
            title,
            state,
            failure: false,
            gate: None,
        }
    }

    fn blocked(title: &'static str, gate: Arc<Semaphore>) -> Self {
        Self {
            gate: Some(gate),
            ..Self::success(title, PullRequestState::Open)
        }
    }

    fn failure() -> Self {
        Self {
            failure: true,
            ..Self::success("unused", PullRequestState::Open)
        }
    }
}

#[derive(Default)]
struct FakeState {
    calls: Vec<PullRequestRef>,
    replies: VecDeque<Reply>,
    providers: Vec<ForgeProviderStatus>,
}

#[derive(Default)]
struct FakeBackend {
    state: Mutex<FakeState>,
}

impl FakeBackend {
    fn push(&self, reply: Reply) {
        self.state.lock().unwrap().replies.push_back(reply);
    }

    fn calls(&self) -> Vec<PullRequestRef> {
        self.state.lock().unwrap().calls.clone()
    }
}

#[async_trait]
impl ForgeBackend for FakeBackend {
    async fn read_pull_request(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        let reply = {
            let mut state = self.state.lock().unwrap();
            state.calls.push(request.clone());
            state
                .replies
                .pop_front()
                .expect("fake backend reply missing")
        };
        if let Some(gate) = reply.gate {
            gate.acquire().await.unwrap().forget();
        }
        if reply.failure {
            return Err(io::Error::other("backend secret should not escape").into());
        }
        Ok(PullRequestSummary {
            host: request.host.clone(),
            repository: request.repository.clone(),
            number: request.number,
            url: "https://example.test/pr".into(),
            state: reply.state,
            title: reply.title.into(),
            head_branch: "feature".into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: None,
            synced_at: "2026-11-29T00:00:00Z".into(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: None,
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        })
    }
    async fn read_detail(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestDetail, ForgeBackendError> {
        Ok(PullRequestDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            summary: self.read_pull_request(request).await?,
            body: None,
            head_sha: None,
            reviewers: None,
            checks: None,
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
        })
    }
    async fn read_providers(
        &self,
        request: &PullRequestRef,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeBackendError> {
        self.read_pull_request(request).await?;
        Ok(self.state.lock().unwrap().providers.clone())
    }
}

#[cfg(unix)]
#[tokio::test]
async fn host_provider_status_includes_gh_accounts() {
    use super::cli_credentials::CliCredentialConfig;
    use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
    use super::host::{ForgeHost, ForgeHostConfig};
    use std::os::unix::fs::PermissionsExt;
    struct NoPr;
    #[async_trait]
    impl ForgePrDriver for NoPr {
        async fn check_ready(&self, _: &std::path::Path) -> Result<(), GitActionError> {
            Ok(())
        }
        async fn find_open_pr(
            &self,
            _: &std::path::Path,
            _: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            Ok(None)
        }
        async fn create_pr(
            &self,
            _: &std::path::Path,
            _: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            Err(GitActionError::Unavailable("unused".into()))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    std::fs::write(&gh, "#!/bin/sh\nprintf '%s\\n' '{\"hosts\":{\"github.com\":[{\"host\":\"github.com\",\"login\":\"alice\",\"active\":true,\"state\":\"success\"},{\"host\":\"github.com\",\"login\":\"bob\",\"active\":false,\"state\":\"success\"}]}}'\n").unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let backend = Arc::new(FakeBackend::default());
    backend.push(Reply::success("status", PullRequestState::Open));
    backend
        .state
        .lock()
        .unwrap()
        .providers
        .push(ForgeProviderStatus {
            kind: "github".into(),
            label: "GitHub".into(),
            executable: Some("gh".into()),
            status: "available".into(),
            version: None,
            install_hint: String::new(),
            detail: None,
            token_diagnostics: Some(goat2_contracts::ForgeTokenDiagnostics {
                kind: "classic".into(),
                missing_scopes: Some(vec!["workflow".into()]),
            }),
            auth: protocol::ProviderAuth {
                status: "authenticated".into(),
                account: None,
                host: Some("github.com".into()),
                detail: None,
                accounts: None,
            },
        });
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(Arc::new(NoPr)),
        cli_credentials: Some(CliCredentialConfig {
            gh_program: Some(gh),
            env: Some(HashMap::from([
                ("PATH".into(), dir.path().as_os_str().to_owned()),
                ("HOME".into(), dir.path().as_os_str().to_owned()),
            ])),
            search_dirs: Some(vec![]),
            timeout: None,
        }),
        ..Default::default()
    };
    let host = ForgeHost::open(dir.path().into(), Some(config), None);
    let providers = host.forge_providers(None).await.unwrap();
    assert_eq!(
        providers[0]
            .token_diagnostics
            .as_ref()
            .unwrap()
            .missing_scopes
            .as_deref(),
        Some(&["workflow".to_owned()][..])
    );
    let accounts = providers[0].auth.accounts.as_ref().unwrap();
    assert_eq!(
        accounts
            .iter()
            .map(|a| (&*a.account, a.active))
            .collect::<Vec<_>>(),
        vec![("alice", true), ("bob", false)]
    );
}

#[tokio::test]
async fn fake_operations_isolate_flights_cache_and_invalidation() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    for title in ["summary", "detail", "status"] {
        backend.push(Reply::blocked(title, gate.clone()));
    }
    let id = service.open_surface(request());
    let mut summary = Box::pin(service.read(id));
    let mut detail = Box::pin(service.read_detail(id));
    let mut status = Box::pin(service.read_providers(id));
    assert!(poll!(summary.as_mut()).is_pending());
    assert!(poll!(detail.as_mut()).is_pending());
    assert!(poll!(status.as_mut()).is_pending());
    assert_eq!(backend.calls().len(), 3);
    gate.add_permits(3);
    assert_eq!(summary.await.unwrap().title, "summary");
    assert_eq!(detail.await.unwrap().summary.title, "detail");
    assert!(status.await.unwrap().is_empty());
    assert_eq!(service.read(id).await.unwrap().title, "summary");
    assert_eq!(
        service.read_detail(id).await.unwrap().summary.title,
        "detail"
    );
    service.invalidate(&request());
    backend.push(Reply::success("new summary", PullRequestState::Open));
    backend.push(Reply::success("new detail", PullRequestState::Open));
    assert_eq!(service.read(id).await.unwrap().title, "new summary");
    assert_eq!(
        service.read_detail(id).await.unwrap().summary.title,
        "new detail"
    );
}

#[tokio::test]
async fn fresh_read_is_independent_and_does_not_refresh_cache() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("visible", gate.clone()));
    backend.push(Reply::success("fresh", PullRequestState::Open));
    let id = service.open_surface(request());
    let mut visible = Box::pin(service.read(id));
    assert!(poll!(visible.as_mut()).is_pending());
    let fresh = service
        .read_fresh(request(), ForgeOperation::PullRequestSummary)
        .await
        .unwrap();
    assert!(matches!(fresh, ForgeRead::Summary(s) if s.title == "fresh"));
    assert_eq!(backend.calls().len(), 2);
    gate.add_permits(1);
    assert_eq!(visible.await.unwrap().title, "visible");
    assert_eq!(service.read(id).await.unwrap().title, "visible");
    backend.push(Reply::success(
        "fresh despite cache",
        PullRequestState::Open,
    ));
    assert!(
        matches!(service.read_fresh(request(), ForgeOperation::PullRequestSummary).await, Ok(ForgeRead::Summary(s)) if s.title == "fresh despite cache")
    );
    assert_eq!(service.read(id).await.unwrap().title, "visible");
    assert_eq!(service.state.lock().unwrap().surfaces.len(), 1);
}

#[tokio::test]
async fn fresh_invalidation_and_failure_close_leases() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("stale", gate.clone()));
    let mut fresh = Box::pin(service.read_fresh(request(), ForgeOperation::PullRequestSummary));
    assert!(poll!(fresh.as_mut()).is_pending());
    service.invalidate(&request());
    gate.add_permits(1);
    assert!(matches!(fresh.await, Err(ForgeError::Invalidated)));
    backend.push(Reply::failure());
    assert!(matches!(
        service
            .read_fresh(request(), ForgeOperation::PullRequestSummary)
            .await,
        Err(ForgeError::BackendFailed)
    ));
    let state = service.state.lock().unwrap();
    assert!(state.cache.is_empty());
    assert!(state.surfaces.is_empty());
    assert_eq!(state.fresh_flights, 0);
}

#[tokio::test]
async fn fresh_admission_is_bounded_and_drop_releases_it() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    let mut reads = Vec::new();
    for _ in 0..MAX_FLIGHTS {
        backend.push(Reply::blocked("held", gate.clone()));
        let mut read = Box::pin(service.read_fresh(request(), ForgeOperation::PullRequestSummary));
        assert!(poll!(read.as_mut()).is_pending());
        reads.push(read);
    }
    assert!(matches!(
        service
            .read_fresh(request(), ForgeOperation::PullRequestSummary)
            .await,
        Err(ForgeError::Busy)
    ));
    drop(reads.pop());
    backend.push(Reply::success("released", PullRequestState::Open));
    assert!(
        matches!(service.read_fresh(request(), ForgeOperation::PullRequestSummary).await, Ok(ForgeRead::Summary(s)) if s.title == "released")
    );
    drop(reads);
    let state = service.state.lock().unwrap();
    assert_eq!(state.fresh_flights, 0);
    assert!(state.surfaces.is_empty());
}

fn request() -> PullRequestRef {
    PullRequestRef {
        cwd: "/repo".into(),
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(1).unwrap(),
    }
}

fn setup() -> (ForgeService, Arc<FakeBackend>, Arc<FakeClock>) {
    let backend = Arc::new(FakeBackend::default());
    let clock = Arc::new(FakeClock::new());
    let mut service = ForgeService::new(backend.clone());
    service.clock = clock.clone();
    (service, backend, clock)
}

#[tokio::test]
async fn closed_surface_never_calls_backend_even_when_read_was_created_before_close() {
    let (service, backend, _) = setup();
    let id = service.open_surface(request());
    let read = service.read(id);
    assert!(service.close_surface(id));
    assert_eq!(read.await, Err(ForgeError::SurfaceClosed));
    assert_eq!(service.read(id).await, Err(ForgeError::SurfaceClosed));
    assert_eq!(
        ForgeError::SurfaceClosed.to_string(),
        "pull request surface is closed"
    );
    assert!(backend.calls().is_empty());
}

#[tokio::test]
async fn success_is_cached_until_exactly_sixty_seconds() {
    let (service, backend, clock) = setup();
    backend.push(Reply::success("first", PullRequestState::Open));
    backend.push(Reply::success("second", PullRequestState::Open));
    let key = request();
    let id = service.open_surface(key.clone());
    assert!(backend.calls().is_empty());
    assert_eq!(service.read(id).await.unwrap().title, "first");
    clock.advance(59);
    assert_eq!(service.read(id).await.unwrap().title, "first");
    assert_eq!(backend.calls(), vec![key.clone()]);
    clock.advance(1);
    assert_eq!(service.read(id).await.unwrap().title, "second");
    assert_eq!(backend.calls(), vec![key.clone(), key]);
}

#[tokio::test]
async fn merged_summary_is_cached_until_exactly_ten_minutes() {
    let (service, backend, clock) = setup();
    backend.push(Reply::success("merged", PullRequestState::Merged));
    backend.push(Reply::success("refetched", PullRequestState::Merged));
    let id = service.open_surface(request());
    assert_eq!(service.read(id).await.unwrap().title, "merged");
    clock.advance(599);
    assert_eq!(service.read(id).await.unwrap().title, "merged");
    assert_eq!(backend.calls().len(), 1);
    clock.advance(1);
    assert_eq!(service.read(id).await.unwrap().title, "refetched");
    assert_eq!(backend.calls().len(), 2);
}

#[tokio::test]
async fn failure_is_sanitized_and_not_cached() {
    let (service, backend, _) = setup();
    backend.push(Reply::failure());
    backend.push(Reply::success("recovered", PullRequestState::Open));
    let id = service.open_surface(request());
    let err = service.read(id).await.unwrap_err();
    assert_eq!(err, ForgeError::BackendFailed);
    assert_eq!(err.to_string(), "pull request read failed");
    assert!(!format!("{err:?}").contains("backend secret"));
    assert_eq!(service.read(id).await.unwrap().title, "recovered");
    assert_eq!(backend.calls().len(), 2);
}

#[tokio::test]
async fn concurrent_identical_reads_share_one_call() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("shared", gate.clone()));
    let first_id = service.open_surface(request());
    let second_id = service.open_surface(request());
    let mut first = Box::pin(service.read(first_id));
    let mut second = Box::pin(service.read(second_id));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    assert_eq!(backend.calls(), vec![request()]);
    gate.add_permits(1);
    let (a, b) = join!(first, second);
    assert_eq!(a.unwrap().title, "shared");
    assert_eq!(b.unwrap().title, "shared");
    assert_eq!(backend.calls().len(), 1);
}

#[tokio::test]
async fn concurrent_failure_is_shared_but_a_later_read_retries() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply {
        gate: Some(gate.clone()),
        ..Reply::failure()
    });
    backend.push(Reply::success("recovered", PullRequestState::Open));
    let id = service.open_surface(request());
    let mut first = Box::pin(service.read(id));
    let mut second = Box::pin(service.read(id));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    assert_eq!(backend.calls().len(), 1);
    gate.add_permits(1);
    let (a, b) = join!(first, second);
    assert_eq!(a, Err(ForgeError::BackendFailed));
    assert_eq!(b, Err(ForgeError::BackendFailed));
    assert_eq!(service.read(id).await.unwrap().title, "recovered");
    assert_eq!(backend.calls().len(), 2);
}

#[tokio::test]
async fn read_future_is_send() {
    fn assert_send<T: Send>(_: &T) {}
    let (service, _, _) = setup();
    let id = service.open_surface(request());
    assert_send(&service.read(id));
}

#[tokio::test]
async fn every_input_field_separates_cache_and_flights() {
    let (service, backend, _) = setup();
    let original = request();
    let mut requests = vec![original.clone()];
    let mut different_cwd = original.clone();
    different_cwd.cwd = "/another-checkout".into();
    requests.push(different_cwd);
    let mut different_host = original.clone();
    different_host.host = "forge.example".into();
    requests.push(different_host);
    let mut different_repository = original.clone();
    different_repository.repository = "owner/other".into();
    requests.push(different_repository);
    let mut different_number = original;
    different_number.number = NonZeroU32::new(2).unwrap();
    requests.push(different_number);

    let gate = Arc::new(Semaphore::new(0));
    for _ in &requests {
        backend.push(Reply::blocked("separate", gate.clone()));
    }
    let ids: Vec<_> = requests
        .iter()
        .cloned()
        .map(|r| service.open_surface(r))
        .collect();
    let mut reads: Vec<_> = ids.iter().map(|id| Box::pin(service.read(*id))).collect();
    for read in &mut reads {
        assert!(poll!(read.as_mut()).is_pending());
    }
    assert_eq!(backend.calls(), requests);
    gate.add_permits(reads.len());
    for (read, expected) in reads.into_iter().zip(&requests) {
        let summary = read.await.unwrap();
        assert_eq!(
            (&summary.host, &summary.repository, summary.number),
            (&expected.host, &expected.repository, expected.number)
        );
    }
    for id in ids {
        assert_eq!(service.read(id).await.unwrap().title, "separate");
    }
    assert_eq!(backend.calls(), requests);
}

#[tokio::test]
async fn surface_handles_are_unique_and_reference_counted() {
    let (service, backend, _) = setup();
    backend.push(Reply::success("cached", PullRequestState::Open));
    let first = service.open_surface(request());
    let second = service.open_surface(request());
    assert_ne!(first, second);
    assert_eq!(service.read(first).await.unwrap().title, "cached");
    assert!(service.close_surface(first));
    assert!(!service.close_surface(first));
    assert_eq!(service.read(first).await, Err(ForgeError::SurfaceClosed));
    assert_eq!(service.read(second).await.unwrap().title, "cached");
    assert!(service.close_surface(second));
    assert_eq!(service.read(second).await, Err(ForgeError::SurfaceClosed));
    let reopened = service.open_surface(request());
    assert_ne!(reopened, second);
    assert_eq!(service.read(reopened).await.unwrap().title, "cached");
    assert_eq!(backend.calls().len(), 1);
    let (another_service, _, _) = setup();
    assert!(!another_service.close_surface(reopened));
    assert_eq!(
        another_service.read(reopened).await,
        Err(ForgeError::SurfaceClosed)
    );
}

#[tokio::test]
async fn closing_last_surface_cancels_flight_and_reopen_starts_a_new_one() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("old", gate));
    let new_gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("new", new_gate.clone()));
    let first_id = service.open_surface(request());
    let mut old_read = Box::pin(service.read(first_id));
    assert!(poll!(old_read.as_mut()).is_pending());
    assert!(service.close_surface(first_id));
    let new_id = service.open_surface(request());
    let mut new_read = Box::pin(service.read(new_id));
    assert!(poll!(new_read.as_mut()).is_pending());
    assert_eq!(old_read.await, Err(ForgeError::SurfaceClosed));
    let mut joined = Box::pin(service.read(new_id));
    assert!(poll!(joined.as_mut()).is_pending());
    assert_eq!(backend.calls().len(), 2);
    new_gate.add_permits(1);
    let (new_result, joined_result) = join!(new_read, joined);
    assert_eq!(new_result.unwrap().title, "new");
    assert_eq!(joined_result.unwrap().title, "new");
    assert_eq!(service.read(new_id).await.unwrap().title, "new");
    assert_eq!(backend.calls().len(), 2);
}

#[tokio::test]
async fn dropping_one_waiter_keeps_shared_read_alive_but_dropping_all_cancels_it() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("shared", gate.clone()));
    let id = service.open_surface(request());
    let mut first = Box::pin(service.read(id));
    let mut second = Box::pin(service.read(id));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    drop(first);
    gate.add_permits(1);
    assert_eq!(second.await.unwrap().title, "shared");
    assert_eq!(backend.calls().len(), 1);

    let another = PullRequestRef {
        number: NonZeroU32::new(2).unwrap(),
        ..request()
    };
    let another_id = service.open_surface(another);
    let abandoned_gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("abandoned", abandoned_gate));
    backend.push(Reply::success("retry", PullRequestState::Open));
    let mut abandoned = Box::pin(service.read(another_id));
    assert!(poll!(abandoned.as_mut()).is_pending());
    drop(abandoned);
    assert_eq!(service.read(another_id).await.unwrap().title, "retry");
    assert_eq!(backend.calls().len(), 3);
}

#[tokio::test]
async fn closing_one_surface_does_not_cancel_another_surface_reading_same_pr() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("shared", gate.clone()));
    let first_id = service.open_surface(request());
    let second_id = service.open_surface(request());
    let mut first = Box::pin(service.read(first_id));
    let mut second = Box::pin(service.read(second_id));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    assert!(service.close_surface(first_id));
    gate.add_permits(1);
    let (closed, open) = join!(first, second);
    assert_eq!(closed, Err(ForgeError::SurfaceClosed));
    assert_eq!(open.unwrap().title, "shared");
    assert_eq!(backend.calls().len(), 1);
}

#[tokio::test]
async fn invalidation_between_shared_waiter_completions_preserves_new_generation() {
    let (service, backend, _) = setup();
    let key = request();
    let id = service.open_surface(key.clone());
    let old_gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("old", old_gate.clone()));
    backend.push(Reply::success("new", PullRequestState::Open));
    let mut first = Box::pin(service.read(id));
    let mut second = Box::pin(service.read(id));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    old_gate.add_permits(1);
    assert_eq!(first.await.unwrap().title, "old");
    service.invalidate(&key);
    assert_eq!(service.read(id).await.unwrap().title, "new");
    assert_eq!(second.await, Err(ForgeError::Invalidated));
    assert_eq!(service.read(id).await.unwrap().title, "new");
    assert_eq!(backend.calls().len(), 2);
}

#[tokio::test]
async fn invalidation_cancels_blocked_flight_without_removing_its_replacement() {
    let (service, backend, _) = setup();
    let key = request();
    let id = service.open_surface(key.clone());
    let old_gate = Arc::new(Semaphore::new(0));
    let new_gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("old", old_gate));
    backend.push(Reply::blocked("new", new_gate.clone()));
    let mut old = Box::pin(service.read(id));
    assert!(poll!(old.as_mut()).is_pending());
    service.invalidate(&key);
    let mut new = Box::pin(service.read(id));
    assert!(poll!(new.as_mut()).is_pending());
    assert_eq!(old.await, Err(ForgeError::Invalidated));
    let mut joined = Box::pin(service.read(id));
    assert!(poll!(joined.as_mut()).is_pending());
    assert_eq!(backend.calls().len(), 2);
    new_gate.add_permits(1);
    assert_eq!(new.await.unwrap().title, "new");
    assert_eq!(joined.await.unwrap().title, "new");
    assert_eq!(service.read(id).await.unwrap().title, "new");
}

#[tokio::test]
async fn waiter_and_flight_limits_return_busy_without_dispatch() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("one", gate.clone()));
    let id = service.open_surface(request());
    let mut waiters: Vec<_> = (0..MAX_WAITERS)
        .map(|_| Box::pin(service.read(id)))
        .collect();
    for waiter in &mut waiters {
        assert!(poll!(waiter.as_mut()).is_pending());
    }
    assert_eq!(service.read(id).await, Err(ForgeError::Busy));
    assert_eq!(backend.calls().len(), 1);
    drop(waiters);
    assert!(service.state.lock().unwrap().flights.is_empty());

    let mut ids = Vec::new();
    for n in 1..=MAX_FLIGHTS as u32 + 1 {
        let key = PullRequestRef {
            number: NonZeroU32::new(n).unwrap(),
            ..request()
        };
        ids.push(service.open_surface(key));
        backend.push(Reply::blocked("held", gate.clone()));
    }
    let mut reads: Vec<_> = ids[..MAX_FLIGHTS]
        .iter()
        .map(|id| Box::pin(service.read(*id)))
        .collect();
    for read in &mut reads {
        assert!(poll!(read.as_mut()).is_pending());
    }
    assert_eq!(service.read(ids[MAX_FLIGHTS]).await, Err(ForgeError::Busy));
    assert_eq!(backend.calls().len(), 1 + MAX_FLIGHTS);
    drop(reads);
    let state = service.state.lock().unwrap();
    assert!(state.flights.is_empty());
    assert!(state.cache.is_empty());
}

#[test]
fn raw_summary_validation_enforces_fields_nullability_bounds_and_identity() {
    use serde_json::{Value, json};
    let key = request();
    let valid = json!({
        "host": "github.com", "repository": "owner/repo", "number": 1,
        "url": "https://example.test/pr", "state": "future-state", "title": "ok",
        "headBranch": "feature", "baseBranch": "main", "isDraft": false,
        "updatedAt": null, "syncedAt": "now",
        "author": {"login": "user", "name": null, "avatarUrl": null, "isBot": false},
        "additions": 4294967295u64, "deletions": 0, "changedFiles": 1,
        "reviewDecision": "future-review", "checksState": "future-check", "mergeability": "future-merge", "rebaseRequired": false,
        "viewerReviewRequested": true, "mergedAt": "2026-12-04T08:00:00Z", "closedAt": "2026-12-04T08:00:00Z"
    });
    assert!(protocol::validate_summary(valid.clone(), &key).is_ok());
    let mut variants: Vec<Value> = Vec::new();
    for required in [
        "host",
        "repository",
        "number",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "isDraft",
        "updatedAt",
        "syncedAt",
    ] {
        let mut v = valid.clone();
        v.as_object_mut().unwrap().remove(required);
        variants.push(v);
    }
    for optional in [
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
        "viewerReviewRequested",
        "mergedAt",
        "closedAt",
    ] {
        let mut v = valid.clone();
        v[optional] = Value::Null;
        variants.push(v);
    }
    for (field, bad) in [
        ("viewerReviewRequested", json!("yes")),
        ("mergedAt", json!("")),
        ("mergedAt", json!("   ")),
        ("mergedAt", json!(123)),
        ("closedAt", json!("")),
        ("closedAt", json!(false)),
    ] {
        let mut v = valid.clone();
        v[field] = bad;
        variants.push(v);
    }
    for count in [json!(-1), json!(1.5), json!(4294967296u64)] {
        let mut v = valid.clone();
        v["additions"] = count;
        variants.push(v);
    }
    for number in [json!(0), json!(1.5), json!(4294967296u64), json!(2)] {
        let mut v = valid.clone();
        v["number"] = number;
        variants.push(v);
    }
    for (field, replacement) in [
        ("host", json!("other")),
        ("repository", json!("other/repo")),
        ("extra", json!("secret")),
    ] {
        let mut v = valid.clone();
        v[field] = replacement;
        variants.push(v);
    }
    for field in ["login", "name", "avatarUrl"] {
        let mut v = valid.clone();
        v["author"].as_object_mut().unwrap().remove(field);
        variants.push(v);
    }
    let mut v = valid.clone();
    v["author"]["isBot"] = Value::Null;
    variants.push(v);
    let mut v = valid.clone();
    v["author"]["unknown"] = json!("secret");
    variants.push(v);
    for invalid in variants {
        assert_eq!(
            protocol::validate_summary(invalid, &key),
            Err(ForgeError::Transport)
        );
    }
    let mut optional_absent = valid;
    for field in [
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
        "viewerReviewRequested",
        "mergedAt",
        "closedAt",
    ] {
        optional_absent.as_object_mut().unwrap().remove(field);
    }
    assert!(protocol::validate_summary(optional_absent, &key).is_ok());
}

#[tokio::test]
async fn closing_one_waiter_and_dropping_the_other_cancels_the_shared_call() {
    let (service, backend, _) = setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("abandoned", gate));
    backend.push(Reply::success("replacement", PullRequestState::Open));
    let closed_id = service.open_surface(request());
    let open_id = service.open_surface(request());
    let mut closed = Box::pin(service.read(closed_id));
    let mut abandoned = Box::pin(service.read(open_id));
    assert!(poll!(closed.as_mut()).is_pending());
    assert!(poll!(abandoned.as_mut()).is_pending());
    assert!(service.close_surface(closed_id));
    drop(abandoned);
    assert!(service.state.lock().unwrap().flights.is_empty());
    assert_eq!(
        poll!(closed.as_mut()),
        std::task::Poll::Ready(Err(ForgeError::SurfaceClosed))
    );
    assert_eq!(service.read(open_id).await.unwrap().title, "replacement");
    assert_eq!(backend.calls().len(), 2);
}

use super::credentials::{
    CredentialError, CredentialId, CredentialIdentity, CredentialMaterial, CredentialMetadata,
    CredentialSnapshot, CredentialSource, CredentialStore,
};
use crate::secrets::{
    SecretValue,
    one_password::{OnePasswordReader, Run},
};
use goat2_contracts::SecretReference;
use std::sync::atomic::AtomicUsize;

fn metadata(account: &str) -> CredentialMetadata {
    CredentialMetadata {
        provider: "github".into(),
        origin: "https://GITHUB.COM:443/".into(),
        account: Some(account.into()),
        secret_kind: None,
    }
}
fn context(execution: &str) -> ExecutionContext {
    ExecutionContext {
        execution: execution.into(),
        operation: ForgeOperation::PullRequestSummary,
    }
}
fn direct(value: &str) -> CredentialMaterial {
    CredentialMaterial::Value(SecretValue::new(value))
}

/// A queued scoped reply: the title to return and an optional gate held before returning it.
type ScopedReply = (&'static str, Option<Arc<Semaphore>>);

#[derive(Default)]
struct ScopedFake {
    calls: Mutex<Vec<(String, CredentialIdentity)>>,
    replies: Mutex<VecDeque<ScopedReply>>,
}
impl ScopedFake {
    fn push(&self, title: &'static str, gate: Option<Arc<Semaphore>>) {
        self.replies.lock().unwrap().push_back((title, gate));
    }
    fn values(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(v, _)| v.clone())
            .collect()
    }
}
impl ScopedForgeBackend for ScopedFake {
    fn dispatch(
        &self,
        request: &PullRequestRef,
        _context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        self.calls
            .lock()
            .unwrap()
            .push((value.expose().into(), identity.clone()));
        let (title, gate) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("scoped reply missing");
        let request = request.clone();
        Ok(async move {
            if let Some(gate) = gate {
                gate.acquire().await.unwrap().forget();
            }
            Ok(PullRequestSummary {
                host: request.host,
                repository: request.repository,
                number: request.number,
                url: "https://example.test/pr".into(),
                state: PullRequestState::Open,
                title: title.into(),
                head_branch: "feature".into(),
                base_branch: "main".into(),
                is_draft: false,
                updated_at: None,
                synced_at: "2026-11-29T00:00:00Z".into(),
                author: None,
                additions: None,
                deletions: None,
                changed_files: None,
                review_decision: None,
                checks_state: None,
                mergeability: None,
                rebase_required: None,
                labels: None,
                viewer_review_requested: None,
                merged_at: None,
                closed_at: None,
                watching: None,
            })
        }
        .boxed())
    }
}
fn scoped_setup() -> (ForgeService, Arc<ScopedFake>) {
    let backend = Arc::new(ScopedFake::default());
    (ForgeService::with_credentials(backend.clone()), backend)
}
fn scoped_surface(
    service: &ForgeService,
    source: Arc<dyn CredentialSource>,
    execution: &str,
) -> SurfaceId {
    service
        .open_scoped_surface(request(), context(execution), source)
        .unwrap()
}

#[tokio::test]
async fn scoped_same_checkout_pr_accounts_and_execution_do_not_share_cache_or_flights() {
    let directory = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
    let a = store
        .create(metadata("account-a"), direct("CANARY-account-a"))
        .unwrap();
    let b = store
        .create(metadata("account-b"), direct("CANARY-account-b"))
        .unwrap();
    let (service, backend) = scoped_setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push("account-a result", Some(gate.clone()));
    backend.push("account-b result", Some(gate.clone()));
    backend.push("other machine result", None);
    let first = scoped_surface(
        &service,
        Arc::new(store.source(a.clone(), None)),
        "machine-a",
    );
    let second = scoped_surface(&service, Arc::new(store.source(b, None)), "machine-a");
    let other = scoped_surface(&service, Arc::new(store.source(a, None)), "machine-b");
    let mut first_read = Box::pin(service.read(first));
    let mut second_read = Box::pin(service.read(second));
    assert!(poll!(first_read.as_mut()).is_pending());
    assert!(poll!(second_read.as_mut()).is_pending());
    assert_eq!(backend.values(), ["CANARY-account-a", "CANARY-account-b"]);
    gate.add_permits(2);
    assert_eq!(first_read.await.unwrap().title, "account-a result");
    assert_eq!(second_read.await.unwrap().title, "account-b result");
    assert_eq!(service.read(first).await.unwrap().title, "account-a result");
    assert_eq!(
        service.read(second).await.unwrap().title,
        "account-b result"
    );
    assert_eq!(
        service.read(other).await.unwrap().title,
        "other machine result"
    );
    assert_eq!(backend.values().len(), 3);
    let identity = &backend.calls.lock().unwrap()[0].1;
    assert!(!format!("{identity:?}").contains("CANARY-account-a"));
    assert!(!identity.source_fingerprint().contains("CANARY"));
}

struct ControlledRun {
    value: Mutex<String>,
    calls: AtomicUsize,
}
#[async_trait]
impl Run for ControlledRun {
    async fn run(&self, _program: &str, args: &[String]) -> Result<Vec<u8>, ()> {
        assert_eq!(args[0..2], ["--cache=false", "read"]);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.value.lock().unwrap().as_bytes().to_vec())
    }
}
fn vault_source(
    store: &Arc<CredentialStore>,
    id: CredentialId,
    runner: Arc<ControlledRun>,
) -> Arc<dyn CredentialSource> {
    let accounts = [("onepassword".to_owned(), "test-account".to_owned())]
        .into_iter()
        .collect();
    let reader = Arc::new(OnePasswordReader::with_run(accounts, "test-op", runner));
    Arc::new(store.source(id, Some(reader)))
}
fn vault_ref() -> CredentialMaterial {
    CredentialMaterial::Reference(SecretReference {
        provider: "onepassword".into(),
        reference: "op://vault/item/token".into(),
    })
}

#[tokio::test]
async fn same_vault_reference_rotation_changes_fingerprint_and_never_reuses_cached_value() {
    let directory = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
    let id = store.create(metadata("account-a"), vault_ref()).unwrap();
    let runner = Arc::new(ControlledRun {
        value: Mutex::new("CANARY-vault-old".into()),
        calls: AtomicUsize::new(0),
    });
    let source = vault_source(&store, id.clone(), runner.clone());
    let old = source.snapshot().await.unwrap();
    let (service, backend) = scoped_setup();
    backend.push("old result", None);
    backend.push("rotated result", None);
    let surface = scoped_surface(&service, source.clone(), "machine-a");
    assert_eq!(service.read(surface).await.unwrap().title, "old result");
    *runner.value.lock().unwrap() = "CANARY-vault-new".into();
    let new = source.snapshot().await.unwrap();
    assert_eq!(old.identity().configured(), new.identity().configured());
    assert_ne!(
        old.identity().source_fingerprint(),
        new.identity().source_fingerprint()
    );
    assert_eq!(service.read(surface).await.unwrap().title, "rotated result");
    assert_eq!(backend.values(), ["CANARY-vault-old", "CANARY-vault-new"]);
    assert!(runner.calls.load(Ordering::SeqCst) >= 8);
    assert!(!format!("{old:?}").contains("CANARY-vault-old"));
    assert!(!format!("{new:?}").contains("op://"));
}

struct PauseSecondSnapshot {
    inner: Arc<dyn CredentialSource>,
    calls: AtomicUsize,
    gate: Arc<Semaphore>,
}
#[async_trait]
impl CredentialSource for PauseSecondSnapshot {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        let value = self.inner.snapshot().await?;
        if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
            self.gate.acquire().await.unwrap().forget();
        }
        Ok(value)
    }
}

#[tokio::test]
async fn rotate_or_disconnect_after_lookup_refuses_dispatch() {
    for disconnect in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
        let id = store
            .create(metadata("account-a"), direct("CANARY-before-dispatch"))
            .unwrap();
        let gate = Arc::new(Semaphore::new(0));
        let source = Arc::new(PauseSecondSnapshot {
            inner: Arc::new(store.source(id.clone(), None)),
            calls: AtomicUsize::new(0),
            gate: gate.clone(),
        });
        let (service, backend) = scoped_setup();
        let surface = scoped_surface(&service, source, "machine-a");
        let mut read = Box::pin(service.read(surface));
        assert!(poll!(read.as_mut()).is_pending());
        if disconnect {
            store.disconnect(&id).unwrap();
        } else {
            store
                .rotate(&id, metadata("account-a"), direct("CANARY-after-dispatch"))
                .unwrap();
        }
        gate.add_permits(1);
        assert_eq!(read.await, Err(ForgeError::Invalidated));
        assert!(backend.values().is_empty());
    }
}

#[tokio::test]
async fn configured_tombstone_survives_reopen_and_reconnect_keeps_id_and_generation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("forge-credentials");
    let store = CredentialStore::open(&path).unwrap();
    let id = store
        .create(metadata("account-a"), direct("CANARY-disconnected"))
        .unwrap();
    let before = store.source(id.clone(), None).snapshot().await.unwrap();
    assert_eq!(before.identity().origin(), "https://github.com");
    assert_eq!(before.identity().configured(), Some((&id, 1)));
    assert_eq!(store.disconnect(&id).unwrap(), 2);
    let reopened = CredentialStore::open(&path).unwrap();
    assert!(matches!(
        reopened.source(id.clone(), None).snapshot().await,
        Err(CredentialError::Unavailable)
    ));
    let bytes = std::fs::read(path.join(format!("credential-{}.bin", id.as_str()))).unwrap();
    assert!(
        !String::from_utf8(bytes)
            .unwrap()
            .contains("CANARY-disconnected")
    );
    assert_eq!(
        reopened
            .rotate(&id, metadata("account-a"), direct("CANARY-reconnected"))
            .unwrap(),
        3
    );
    let after = reopened.source(id.clone(), None).snapshot().await.unwrap();
    assert_eq!(after.identity().configured(), Some((&id, 3)));
    assert_ne!(before.identity(), after.identity());
}

#[tokio::test]
async fn rotation_fences_completed_waiter_and_old_inflight_completion_across_store_instances() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("forge-credentials");
    let store = CredentialStore::open(&path).unwrap();
    let another_store = CredentialStore::open(&path).unwrap();
    let id = store
        .create(metadata("account-a"), direct("CANARY-old"))
        .unwrap();
    let (service, backend) = scoped_setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push("old result", Some(gate.clone()));
    backend.push("new result", None);
    let surface = scoped_surface(
        &service,
        Arc::new(store.source(id.clone(), None)),
        "machine-a",
    );
    let mut first = Box::pin(service.read(surface));
    let mut second = Box::pin(service.read(surface));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    gate.add_permits(1);
    assert_eq!(first.await.unwrap().title, "old result");
    another_store
        .rotate(&id, metadata("account-a"), direct("CANARY-new"))
        .unwrap();
    assert_eq!(second.await, Err(ForgeError::Invalidated));
    assert_eq!(service.read(surface).await.unwrap().title, "new result");
    assert_eq!(backend.values(), ["CANARY-old", "CANARY-new"]);

    service.invalidate(&request());
    let old_gate = Arc::new(Semaphore::new(0));
    backend.push("stale completion", Some(old_gate.clone()));
    backend.push("latest result", None);
    let mut stale = Box::pin(service.read(surface));
    assert!(poll!(stale.as_mut()).is_pending());
    another_store
        .rotate(&id, metadata("account-a"), direct("CANARY-latest"))
        .unwrap();
    old_gate.add_permits(1);
    assert_eq!(stale.await, Err(ForgeError::Invalidated));
    assert_eq!(service.read(surface).await.unwrap().title, "latest result");
    assert_eq!(service.read(surface).await.unwrap().title, "latest result");
    assert_eq!(
        backend.values(),
        ["CANARY-old", "CANARY-new", "CANARY-new", "CANARY-latest"]
    );
}

#[tokio::test]
async fn vault_rotation_after_lookup_before_dispatch_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
    let id = store.create(metadata("account-a"), vault_ref()).unwrap();
    let runner = Arc::new(ControlledRun {
        value: Mutex::new("CANARY-vault-a".into()),
        calls: AtomicUsize::new(0),
    });
    let gate = Arc::new(Semaphore::new(0));
    // The first snapshot has been admitted to the flight; pause before the dispatch reread.
    struct PauseBeforeSecond {
        inner: Arc<dyn CredentialSource>,
        gate: Arc<Semaphore>,
        calls: AtomicUsize,
    }
    #[async_trait]
    impl CredentialSource for PauseBeforeSecond {
        async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                self.gate.acquire().await.unwrap().forget();
            }
            self.inner.snapshot().await
        }
    }
    let source = Arc::new(PauseBeforeSecond {
        inner: vault_source(&store, id, runner.clone()),
        gate: gate.clone(),
        calls: AtomicUsize::new(0),
    });
    let (service, backend) = scoped_setup();
    let surface = scoped_surface(&service, source, "machine-a");
    let mut read = Box::pin(service.read(surface));
    assert!(poll!(read.as_mut()).is_pending());
    *runner.value.lock().unwrap() = "CANARY-vault-b".into();
    gate.add_permits(1);
    assert_eq!(read.await, Err(ForgeError::Invalidated));
    assert!(backend.values().is_empty());
}

#[tokio::test]
async fn scoped_success_containing_credential_is_refused_and_not_cached() {
    let directory = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
    let id = store
        .create(metadata("account-a"), direct("CANARY-visible"))
        .unwrap();
    let (service, backend) = scoped_setup();
    backend.push("title CANARY-visible", None);
    backend.push("safe title", None);
    let surface = scoped_surface(&service, Arc::new(store.source(id, None)), "machine-a");
    assert_eq!(service.read(surface).await, Err(ForgeError::Transport));
    assert_eq!(service.read(surface).await.unwrap().title, "safe title");
    assert_eq!(backend.values().len(), 2);
}

#[tokio::test]
async fn vault_rotation_between_completed_waiters_invalidates_old_result_and_cache() {
    let directory = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
    let id = store.create(metadata("account-a"), vault_ref()).unwrap();
    let runner = Arc::new(ControlledRun {
        value: Mutex::new("CANARY-vault-old".into()),
        calls: AtomicUsize::new(0),
    });
    let (service, backend) = scoped_setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push("old result", Some(gate.clone()));
    backend.push("new result", None);
    let surface = scoped_surface(
        &service,
        vault_source(&store, id, runner.clone()),
        "machine-a",
    );
    let mut first = Box::pin(service.read(surface));
    let mut second = Box::pin(service.read(surface));
    assert!(poll!(first.as_mut()).is_pending());
    assert!(poll!(second.as_mut()).is_pending());
    gate.add_permits(1);
    assert_eq!(first.await.unwrap().title, "old result");
    *runner.value.lock().unwrap() = "CANARY-vault-new".into();
    assert_eq!(second.await, Err(ForgeError::Invalidated));
    assert_eq!(service.read(surface).await.unwrap().title, "new result");
    assert_eq!(backend.values(), ["CANARY-vault-old", "CANARY-vault-new"]);
}

#[tokio::test]
async fn disconnect_invalidates_cached_and_inflight_reads_for_all_prs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("forge-credentials");
    let store = CredentialStore::open(&path).unwrap();
    let other_store = CredentialStore::open(&path).unwrap();
    let id = store
        .create(metadata("account-a"), direct("CANARY-disconnect"))
        .unwrap();
    let source: Arc<dyn CredentialSource> = Arc::new(store.source(id.clone(), None));
    let (service, backend) = scoped_setup();
    backend.push("cached", None);
    let gate = Arc::new(Semaphore::new(0));
    backend.push("inflight", Some(gate.clone()));
    let first = scoped_surface(&service, source.clone(), "machine-a");
    let second_request = PullRequestRef {
        number: NonZeroU32::new(2).unwrap(),
        ..request()
    };
    let second = service
        .open_scoped_surface(second_request, context("machine-a"), source)
        .unwrap();
    assert_eq!(service.read(first).await.unwrap().title, "cached");
    let mut inflight = Box::pin(service.read(second));
    assert!(poll!(inflight.as_mut()).is_pending());
    other_store.disconnect(&id).unwrap();
    gate.add_permits(1);
    assert_eq!(inflight.await, Err(ForgeError::Invalidated));
    assert_eq!(service.read(first).await, Err(ForgeError::Unavailable));
    let state = service.state.lock().unwrap();
    assert!(state.cache.is_empty());
    assert!(state.flights.is_empty());
    assert_eq!(backend.values().len(), 2);
}

#[test]
fn external_identity_requires_account_and_rejects_non_origin_destinations() {
    let no_account = CredentialMetadata {
        account: None,
        ..metadata("unused")
    };
    assert!(matches!(
        CredentialSnapshot::external(no_account, SecretValue::new("CANARY")),
        Err(CredentialError::Invalid)
    ));
    for origin in [
        "https://user:pass@github.com",
        "https://github.com/path",
        "https://github.com/?token=x",
    ] {
        let bad = CredentialMetadata {
            origin: origin.into(),
            ..metadata("account-a")
        };
        assert!(matches!(
            CredentialSnapshot::external(bad, SecretValue::new("CANARY")),
            Err(CredentialError::Invalid)
        ));
    }
}

#[tokio::test]
async fn successful_or_cached_content_containing_another_admitted_value_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(directory.path().join("forge-credentials")).unwrap();
    let a = store
        .create(metadata("account-a"), direct("CANARY-own-a"))
        .unwrap();
    let b = store
        .create(metadata("account-b"), direct("CANARY-other-b"))
        .unwrap();
    let (service, backend) = scoped_setup();
    let a_surface = scoped_surface(&service, Arc::new(store.source(a, None)), "machine-a");
    let b_surface = scoped_surface(&service, Arc::new(store.source(b, None)), "machine-a");
    backend.push("previously unknown CANARY-other-b", None);
    assert_eq!(
        service.read(a_surface).await.unwrap().title,
        "previously unknown CANARY-other-b"
    );
    let gate = Arc::new(Semaphore::new(0));
    backend.push("held", Some(gate));
    let mut b_read = Box::pin(service.read(b_surface));
    assert!(poll!(b_read.as_mut()).is_pending());
    assert_eq!(service.read(a_surface).await, Err(ForgeError::Transport));
    backend.push("new CANARY-other-b leak", None);
    assert_eq!(service.read(a_surface).await, Err(ForgeError::Transport));
    drop(b_read);
    assert!(service.state.lock().unwrap().admitted_values.is_empty());
}

struct DetailBackend {
    calls: AtomicUsize,
    merged: bool,
}
impl ScopedForgeBackend for DetailBackend {
    fn dispatch(
        &self,
        _request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let request = request.clone();
        let merged = self.merged;
        Ok(async move {
            let summary = PullRequestSummary {
                host: request.host,
                repository: request.repository,
                number: request.number,
                url: "https://example.test/pr".into(),
                state: if merged {
                    PullRequestState::Merged
                } else {
                    PullRequestState::Open
                },
                title: format!("result-{count}"),
                head_branch: "head".into(),
                base_branch: "main".into(),
                is_draft: false,
                updated_at: None,
                synced_at: "now".into(),
                author: None,
                additions: None,
                deletions: None,
                changed_files: None,
                review_decision: None,
                checks_state: None,
                mergeability: None,
                rebase_required: None,
                labels: None,
                viewer_review_requested: None,
                merged_at: None,
                closed_at: None,
                watching: None,
            };
            Ok(ForgeRead::Detail(PullRequestDetail {
                merge_queue: None,
                merge_queue_removal: None,
                closing_issues: None,
                maintainer_can_modify: None,
                can_edit_maintainer_edits: None,
                summary,
                body: Some("body".into()),
                head_sha: None,
                reviewers: None,
                checks: None,
                merge_state_status: None,
                behind_by: None,
                merge_capabilities: None,
            }))
        }
        .boxed())
    }
}

struct ExtendedDetailBackend(DetailBackend);

impl ScopedForgeBackend for ExtendedDetailBackend {
    fn dispatch(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        self.0.dispatch(request, context, identity, value)
    }

    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        let read = self
            .0
            .dispatch_operation(request, context, identity, value, fence)?;
        Ok(async move {
            let ForgeRead::Detail(detail) = read.await? else {
                unreachable!()
            };
            Ok(ForgeRead::DetailWithAssignees(Box::new(
                protocol::PullRequestDetailEnvelope {
                    detail,
                    milestone: None,
                    required_contexts: Some(Box::new(vec!["build".into(), "deploy".into()])),
                    required_policy: Some(Box::new(goat2_contracts::RequiredCheckPolicy {
                        state: goat2_contracts::RequiredCheckPolicyState::Incomplete,
                        contexts: vec![],
                        check_apps: vec![],
                    })),
                    assignees: Some(vec![goat2_contracts::PullRequestActor {
                        login: "octo".into(),
                        name: None,
                        avatar_url: None,
                        is_bot: None,
                    }]),
                },
            )))
        }
        .boxed())
    }
}

#[tokio::test]
async fn extended_detail_survives_cached_and_fresh_scoped_reads() {
    let backend = Arc::new(ExtendedDetailBackend(DetailBackend {
        calls: AtomicUsize::new(0),
        merged: true,
    }));
    let clock = Arc::new(FakeClock::new());
    let mut service = ForgeService::with_credentials(backend.clone());
    service.clock = clock.clone();
    let source = Arc::new(FixedSnapshot(
        Mutex::new(
            CredentialSnapshot::external(metadata("account-a"), SecretValue::new("test-secret"))
                .unwrap(),
        ),
        AtomicUsize::new(0),
    ));
    let context = ExecutionContext {
        execution: "machine".into(),
        operation: ForgeOperation::PullRequestDetail,
    };
    let surface = service
        .open_scoped_surface(request(), context.clone(), source.clone())
        .unwrap();
    let detail = service.read_contract_detail(surface).await.unwrap();
    assert_eq!(
        detail.required_contexts.as_deref().unwrap(),
        &["build", "deploy"]
    );
    assert_eq!(detail.assignees.unwrap()[0].login, "octo");
    assert_eq!(
        service.read_detail(surface).await.unwrap().summary.title,
        "result-1"
    );
    clock.advance(599);
    assert_eq!(
        service
            .read_contract_detail(surface)
            .await
            .unwrap()
            .assignees
            .unwrap()[0]
            .login,
        "octo"
    );
    assert_eq!(backend.0.calls.load(Ordering::SeqCst), 1);
    clock.advance(1);
    assert_eq!(
        service
            .read_contract_detail(surface)
            .await
            .unwrap()
            .summary
            .title,
        "result-2"
    );
    let fresh = service
        .read_fresh_scoped(request(), context, source)
        .await
        .unwrap();
    assert_eq!(
        fresh.into_contract_detail().unwrap().assignees.unwrap()[0].login,
        "octo"
    );
    assert_eq!(backend.0.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn pull_request_get_returns_required_contexts() {
    use super::host::{ForgeHost, ForgeHostConfig};
    let data = tempfile::tempdir().unwrap();
    let backend = Arc::new(ExtendedDetailBackend(DetailBackend {
        calls: AtomicUsize::new(0),
        merged: false,
    }));
    let source = Arc::new(FixedSnapshot(
        Mutex::new(
            CredentialSnapshot::external(metadata("account-a"), SecretValue::new("test-secret"))
                .unwrap(),
        ),
        AtomicUsize::new(0),
    ));
    let host = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend)),
            credential_source: Some(source),
            ..Default::default()
        }),
        None,
    );
    let req = request();
    let pr = goat2_contracts::PullRequestRef {
        host: req.host,
        repository: req.repository,
        number: req.number,
    };
    for refresh in [false, true] {
        let (_, detail) = host
            .pull_request_get(data.path().to_path_buf(), pr.clone(), true, refresh)
            .await
            .unwrap();
        let detail = detail.unwrap();
        assert_eq!(
            detail.required_contexts.as_deref().unwrap(),
            &["build", "deploy"]
        );
        assert_eq!(
            detail.required_policy.unwrap().state,
            goat2_contracts::RequiredCheckPolicyState::Incomplete
        );
    }
}

#[tokio::test]
async fn detail_cache_obeys_open_and_merged_ttl_with_account_scopes() {
    for (merged, ttl) in [(false, 60), (true, 600)] {
        let scratch = crate::forge::test_home().join(".cache/goat2/scratch/forge");
        std::fs::create_dir_all(&scratch).unwrap();
        let directory = tempfile::Builder::new()
            .prefix("detail-")
            .tempdir_in(scratch)
            .unwrap();
        let store = CredentialStore::open(directory.path().join("credentials")).unwrap();
        let backend = Arc::new(DetailBackend {
            calls: AtomicUsize::new(0),
            merged,
        });
        let clock = Arc::new(FakeClock::new());
        let mut service = ForgeService::with_credentials(backend.clone());
        service.clock = clock.clone();
        let mut surfaces = Vec::new();
        for (account, secret) in [
            ("account-a", "CANARY-detail-a"),
            ("account-b", "CANARY-detail-b"),
        ] {
            let id = store.create(metadata(account), direct(secret)).unwrap();
            surfaces.push(
                service
                    .open_scoped_surface(
                        request(),
                        ExecutionContext {
                            execution: "machine".into(),
                            operation: ForgeOperation::PullRequestDetail,
                        },
                        Arc::new(store.source(id, None)),
                    )
                    .unwrap(),
            );
        }
        assert_eq!(
            service
                .read_detail(surfaces[0])
                .await
                .unwrap()
                .summary
                .title,
            "result-1"
        );
        assert_eq!(
            service
                .read_detail(surfaces[1])
                .await
                .unwrap()
                .summary
                .title,
            "result-2"
        );
        clock.advance(ttl - 1);
        assert_eq!(
            service
                .read_detail(surfaces[0])
                .await
                .unwrap()
                .summary
                .title,
            "result-1"
        );
        clock.advance(1);
        assert_eq!(
            service
                .read_detail(surfaces[0])
                .await
                .unwrap()
                .summary
                .title,
            "result-3"
        );
        assert_eq!(backend.calls.load(Ordering::SeqCst), 3);
    }
}

struct FixedSnapshot(Mutex<CredentialSnapshot>, AtomicUsize);
#[async_trait]
impl CredentialSource for FixedSnapshot {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(self.0.lock().unwrap().clone())
    }
}

#[tokio::test]
async fn fresh_scoped_rotation_fences_completion_and_closes_lease() {
    let snapshot = |value| {
        CredentialSnapshot::external(metadata("account-a"), SecretValue::new(value)).unwrap()
    };
    let source = Arc::new(FixedSnapshot(
        Mutex::new(snapshot("old-secret")),
        AtomicUsize::new(0),
    ));
    let (service, backend) = scoped_setup();
    let gate = Arc::new(Semaphore::new(0));
    backend.push("old", Some(gate.clone()));
    let mut fresh =
        Box::pin(service.read_fresh_scoped(request(), context("machine"), source.clone()));
    assert!(poll!(fresh.as_mut()).is_pending());
    *source.0.lock().unwrap() = snapshot("new-secret");
    gate.add_permits(1);
    assert!(matches!(fresh.await, Err(ForgeError::Invalidated)));
    let state = service.state.lock().unwrap();
    assert!(state.cache.is_empty());
    assert!(state.surfaces.is_empty());
    assert!(state.admitted_values.is_empty());
    assert_eq!(state.fresh_flights, 0);
}

#[tokio::test]
async fn fresh_admission_bounds_pending_credential_snapshots() {
    struct PendingSource;
    #[async_trait]
    impl CredentialSource for PendingSource {
        async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
            std::future::pending().await
        }
    }
    let (service, _) = scoped_setup();
    let source = Arc::new(PendingSource);
    let mut reads = Vec::new();
    for _ in 0..MAX_FLIGHTS {
        let mut read =
            Box::pin(service.read_fresh_scoped(request(), context("machine"), source.clone()));
        assert!(poll!(read.as_mut()).is_pending());
        reads.push(read);
    }
    assert!(matches!(
        service
            .read_fresh_scoped(request(), context("machine"), source.clone())
            .await,
        Err(ForgeError::Busy)
    ));
    drop(reads.pop());
    let mut replacement =
        Box::pin(service.read_fresh_scoped(request(), context("machine"), source));
    assert!(poll!(replacement.as_mut()).is_pending());
    drop(replacement);
    drop(reads);
    let state = service.state.lock().unwrap();
    assert_eq!(state.fresh_flights, 0);
    assert!(state.surfaces.is_empty());
}

#[tokio::test]
async fn bitbucket_secret_kinds_are_distinct_cache_identities() {
    use super::credentials::SecretKind;
    let make = |kind| {
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "bitbucket".into(),
                origin: "https://github.com".into(),
                account: Some("same@example.test".into()),
                secret_kind: Some(kind),
            },
            SecretValue::new("CANARY-same-value"),
        )
        .unwrap()
    };
    let access = make(SecretKind::AccessToken);
    let api = make(SecretKind::ApiToken);
    assert_ne!(access.identity(), api.identity());
    assert_eq!(
        serde_json::to_string(&SecretKind::ApiToken).unwrap(),
        "\"apiToken\""
    );
    assert!(serde_json::from_str::<SecretKind>("\"unknown\"").is_err());
    let missing = CredentialMetadata {
        provider: "bitbucket".into(),
        origin: "https://github.com".into(),
        account: None,
        secret_kind: None,
    };
    assert!(matches!(
        CredentialSnapshot::external(missing, SecretValue::new("x")),
        Err(CredentialError::Invalid)
    ));
    let (service, backend) = scoped_setup();
    backend.push("access", None);
    backend.push("api", None);
    let one = scoped_surface(
        &service,
        Arc::new(FixedSnapshot(Mutex::new(access), AtomicUsize::new(0))),
        "same",
    );
    let two = scoped_surface(
        &service,
        Arc::new(FixedSnapshot(Mutex::new(api), AtomicUsize::new(0))),
        "same",
    );
    assert_eq!(service.read(one).await.unwrap().title, "access");
    assert_eq!(service.read(two).await.unwrap().title, "api");
    assert_eq!(service.read(one).await.unwrap().title, "access");
    assert_eq!(backend.values().len(), 2);
}

#[tokio::test]
async fn helper_held_identity_is_refreshed_before_cache_lookup() {
    let make = |digit: u8| {
        CredentialSnapshot::gitlab_cli(
            CredentialMetadata {
                provider: "gitlab".into(),
                origin: "https://github.com".into(),
                account: Some("alice".into()),
                secret_kind: None,
            },
            format!("glab-cli:{}", digit.to_string().repeat(64)),
        )
        .unwrap()
    };
    let source = Arc::new(FixedSnapshot(Mutex::new(make(1)), AtomicUsize::new(0)));
    assert!(source.0.lock().unwrap().value().is_none());
    let backend = Arc::new(DetailBackend {
        calls: AtomicUsize::new(0),
        merged: false,
    });
    let service = ForgeService::with_credentials(backend.clone());
    let mut ctx = context("same");
    ctx.operation = ForgeOperation::PullRequestDetail;
    let surface = service
        .open_scoped_surface(request(), ctx, source.clone())
        .unwrap();
    assert_eq!(
        service.read_detail(surface).await.unwrap().summary.title,
        "result-1"
    );
    let before = source.1.load(Ordering::SeqCst);
    assert_eq!(
        service.read_detail(surface).await.unwrap().summary.title,
        "result-1"
    );
    assert!(source.1.load(Ordering::SeqCst) > before);
    *source.0.lock().unwrap() = make(2);
    assert_eq!(
        service.read_detail(surface).await.unwrap().summary.title,
        "result-2"
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    assert!(!format!("{:?}", source.0.lock().unwrap()).contains("glab-cli:"));
}

#[tokio::test]
async fn dropping_a_fresh_read_leaves_a_pending_visible_flight_running() {
    let (service, backend, _) = setup();
    let visible_gate = Arc::new(Semaphore::new(0));
    let fresh_gate = Arc::new(Semaphore::new(0));
    backend.push(Reply::blocked("visible", visible_gate.clone()));
    backend.push(Reply::blocked("fresh", fresh_gate));
    let id = service.open_surface(request());
    let mut visible = Box::pin(service.read(id));
    assert!(poll!(visible.as_mut()).is_pending());
    let mut fresh = Box::pin(service.read_fresh(request(), ForgeOperation::PullRequestSummary));
    assert!(poll!(fresh.as_mut()).is_pending());
    assert_eq!(backend.calls().len(), 2);
    drop(fresh);
    assert_eq!(service.state.lock().unwrap().fresh_flights, 0);
    visible_gate.add_permits(1);
    assert_eq!(visible.await.unwrap().title, "visible");
    assert_eq!(service.read(id).await.unwrap().title, "visible");
    assert_eq!(backend.calls().len(), 2);
}

#[tokio::test]
async fn fake_provider_status_is_read_per_pull_request() {
    let (service, backend, _) = setup();
    let other = PullRequestRef {
        number: NonZeroU32::new(2).unwrap(),
        ..request()
    };
    let first = service.open_surface(request());
    let second = service.open_surface(other.clone());
    backend.push(Reply::success("one", PullRequestState::Open));
    backend.push(Reply::success("two", PullRequestState::Open));
    service.read_providers(first).await.unwrap();
    service.read_providers(second).await.unwrap();
    assert_eq!(backend.calls(), vec![request(), other.clone()]);
    // Provider status is never cached (zero TTL): each later read reaches the backend with its
    // own PR reference.
    backend.push(Reply::success("one again", PullRequestState::Open));
    backend.push(Reply::success("two again", PullRequestState::Open));
    service.read_providers(second).await.unwrap();
    service.read_providers(first).await.unwrap();
    assert_eq!(
        backend.calls(),
        vec![request(), other.clone(), other, request()]
    );
}

#[test]
fn a_fresh_admission_is_released_when_its_owner_unwinds() {
    let (service, _, _) = setup();
    let state = service.state.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.lock().unwrap().fresh_flights += 1;
        let _admission = FreshAdmission {
            state: state.clone(),
        };
        panic!("surface ID space exhausted");
    }));
    assert!(result.is_err());
    assert_eq!(state.lock().unwrap().fresh_flights, 0);
}

// =========================================================================
// Wave B-3: Multi-PR ForgeHost & Git Branch Ops unit tests
// =========================================================================

fn make_pr_summary(
    number: u32,
    head_branch: &str,
    state: PullRequestState,
    title: &str,
) -> PullRequestSummary {
    PullRequestSummary {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
        url: format!("https://github.com/owner/repo/pull/{number}"),
        state,
        title: title.into(),
        head_branch: head_branch.into(),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some("2026-12-01T10:00:00Z".into()),
        synced_at: "2026-12-01T10:00:00Z".into(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: None,
        mergeability: None,
        rebase_required: None,
        labels: None,
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
        watching: None,
    }
}

struct MultiPrBackend {
    summaries: Mutex<HashMap<u32, PullRequestSummary>>,
    unavailable: Mutex<std::collections::HashSet<u32>>,
}

impl MultiPrBackend {
    fn new(items: Vec<PullRequestSummary>) -> Arc<Self> {
        let mut map = HashMap::new();
        for item in items {
            map.insert(item.number.get(), item);
        }
        Arc::new(Self {
            summaries: Mutex::new(map),
            unavailable: Mutex::new(std::collections::HashSet::new()),
        })
    }
}

#[async_trait]
impl ForgeBackend for MultiPrBackend {
    async fn read_pull_request(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        if self
            .unavailable
            .lock()
            .unwrap()
            .contains(&request.number.get())
        {
            return Err(Box::new(ForgeError::Unavailable));
        }
        self.summaries
            .lock()
            .unwrap()
            .get(&request.number.get())
            .cloned()
            .ok_or_else(|| Box::new(ForgeError::NotFound) as ForgeBackendError)
    }

    async fn read_detail(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestDetail, ForgeBackendError> {
        let summary = self.read_pull_request(request).await?;
        Ok(PullRequestDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            summary,
            body: Some(format!("Body for #{}", request.number)),
            head_sha: Some(format!("sha-{}", request.number)),
            reviewers: None,
            checks: None,
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
        })
    }

    async fn read_providers(
        &self,
        _request: &PullRequestRef,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeBackendError> {
        Ok(Vec::new())
    }
}

fn run_git_sync(cwd: &std::path::Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@goat.local")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@goat.local")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_test_repo_with_origin() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("origin.git");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    run_git_sync(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git_sync(&work, &["init", "--initial-branch=main"]);
    run_git_sync(&work, &["config", "user.name", "GOAT Test"]);
    run_git_sync(&work, &["config", "user.email", "test@goat.local"]);
    run_git_sync(&work, &["config", "commit.gpgsign", "false"]);
    run_git_sync(&work, &["config", "tag.gpgsign", "false"]);
    std::fs::write(work.join("README.md"), "hello\n").unwrap();
    run_git_sync(&work, &["add", "README.md"]);
    run_git_sync(&work, &["commit", "-m", "initial"]);
    run_git_sync(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run_git_sync(&work, &["push", "-u", "origin", "main"]);
    run_git_sync(&work, &["remote", "set-head", "origin", "main"]);
    (dir, bare, work)
}

#[tokio::test]
async fn multi_pr_link_update_unlink_forget_and_persistence_roundtrip() {
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let cwd = repo.path().to_path_buf();
    let tid = ThreadId::new("th-multi");

    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let pr1 = make_pr_summary(1, "feat/one", PullRequestState::Open, "PR One");
    let pr2 = make_pr_summary(2, "feat/two", PullRequestState::Open, "PR Two");

    // 1. Linking PR #1 and PR #2 keeps BOTH.
    forge.link_thread_pr(tid.clone(), cwd.clone(), pr1.clone());
    forge.link_thread_pr(tid.clone(), cwd.clone(), pr2.clone());
    let all = forge.linked_thread_prs(&tid);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].summary.number.get(), 1);
    assert_eq!(all[1].summary.number.get(), 2);
    assert_eq!(
        forge.linked_thread_pr(&tid).unwrap().summary.number.get(),
        2
    );

    // 2. Updating PR #1 (with different host/repo casing) updates only PR #1, preserving PR #2.
    let mut pr1_updated =
        make_pr_summary(1, "feat/one", PullRequestState::Merged, "PR One Updated");
    pr1_updated.host = "GITHUB.COM".into();
    pr1_updated.repository = "Owner/Repo".into();
    forge.link_thread_pr(tid.clone(), cwd.clone(), pr1_updated);
    let all = forge.linked_thread_prs(&tid);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].summary.title, "PR One Updated");
    assert_eq!(all[0].summary.state, PullRequestState::Merged);
    assert_eq!(all[1].summary.number.get(), 2);
    assert_eq!(all[1].summary.title, "PR Two");
    // Primary prefers open PR #2 over merged PR #1.
    assert_eq!(
        forge.linked_thread_pr(&tid).unwrap().summary.number.get(),
        2
    );

    // 3. Reloading from disk preserves both linked PRs.
    let reloaded = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let reloaded_all = reloaded.linked_thread_prs(&tid);
    assert_eq!(reloaded_all.len(), 2);
    assert_eq!(reloaded_all[0].summary.title, "PR One Updated");
    assert_eq!(reloaded_all[1].summary.number.get(), 2);

    // 4. Unlinking PR #1 leaves PR #2 intact and persists.
    let mut rx = reloaded.subscribe_invalidations();
    assert!(
        reloaded
            .unlink_thread_pr(
                &tid,
                &goat2_contracts::PullRequestRef {
                    host: "github.com".into(),
                    repository: "owner/repo".into(),
                    number: NonZeroU32::new(1).unwrap(),
                }
            )
            .unwrap()
    );
    let inv = rx.try_recv().expect("unlink should invalidate PR #1");
    assert_eq!(inv.number.get(), 1);
    assert!(
        !reloaded
            .unlink_thread_pr(
                &tid,
                &goat2_contracts::PullRequestRef {
                    host: "github.com".into(),
                    repository: "owner/repo".into(),
                    number: NonZeroU32::new(1).unwrap(),
                }
            )
            .unwrap()
    );
    let remaining = reloaded.linked_thread_prs(&tid);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].summary.number.get(), 2);

    // 5. forget_thread_prs clears all remaining PRs and persists.
    reloaded.forget_thread_prs(&tid);
    assert!(reloaded.linked_thread_prs(&tid).is_empty());
    assert!(reloaded.linked_thread_pr(&tid).is_none());
    let reloaded_after_forget = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    assert!(reloaded_after_forget.linked_thread_prs(&tid).is_empty());
}

#[test]
fn legacy_single_pr_and_multi_pr_json_load_seamlessly_and_deduplicate() {
    use super::host::{ForgeHost, ForgeHostConfig, LinkedPullRequest};
    use goat2_contracts::ThreadId;

    let data = tempfile::tempdir().unwrap();
    let cwd = std::path::PathBuf::from("/work/repo");
    let legacy_pr = LinkedPullRequest {
        cwd: cwd.clone(),
        summary: make_pr_summary(10, "feat/legacy", PullRequestState::Open, "Legacy"),
        linked_at: None,
        dismissed: false,
    };
    let dup_a = LinkedPullRequest {
        cwd: cwd.clone(),
        summary: make_pr_summary(20, "feat/a", PullRequestState::Open, "Old Title"),
        linked_at: None,
        dismissed: false,
    };
    let mut dup_b = LinkedPullRequest {
        cwd: cwd.clone(),
        summary: make_pr_summary(20, "feat/a", PullRequestState::Open, "New Title"),
        linked_at: None,
        dismissed: false,
    };
    dup_b.summary.repository = "OWNER/REPO".into();
    let other = LinkedPullRequest {
        cwd,
        summary: make_pr_summary(21, "feat/b", PullRequestState::Open, "Second"),
        linked_at: None,
        dismissed: false,
    };

    let raw = serde_json::json!({
        "th-legacy": legacy_pr,
        "th-array": [dup_a, other, dup_b],
        "th-empty": [],
    });
    std::fs::write(
        data.path().join("thread-prs.json"),
        serde_json::to_vec_pretty(&raw).unwrap(),
    )
    .unwrap();

    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let legacy = forge.linked_thread_prs(&ThreadId::new("th-legacy"));
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].summary.number.get(), 10);

    let array = forge.linked_thread_prs(&ThreadId::new("th-array"));
    assert_eq!(array.len(), 2);
    assert_eq!(array[0].summary.number.get(), 20);
    assert_eq!(array[0].summary.title, "New Title");
    assert_eq!(array[1].summary.number.get(), 21);

    assert!(
        forge
            .linked_thread_prs(&ThreadId::new("th-empty"))
            .is_empty()
    );
}

#[tokio::test]
async fn multi_pr_git_status_matching_thread_pull_request_refresh_and_cwd_invalidation() {
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();

    let pr1_cached = make_pr_summary(1, "feat/a", PullRequestState::Open, "PR 1 Old");
    let pr2_cached = make_pr_summary(2, "feat/b", PullRequestState::Open, "PR 2 Old");
    let pr3_merged = make_pr_summary(3, "feat/a", PullRequestState::Merged, "PR 3 Merged");
    let pr4_missing = make_pr_summary(4, "feat/stale", PullRequestState::Open, "PR 4 Cached Stale");

    let pr1_fresh = make_pr_summary(1, "feat/a", PullRequestState::Open, "PR 1 Fresh");
    let pr2_fresh = make_pr_summary(2, "feat/b", PullRequestState::Open, "PR 2 Fresh");
    let backend = MultiPrBackend::new(vec![
        pr1_fresh.clone(),
        pr2_fresh.clone(),
        pr3_merged.clone(),
    ]);
    // Simulate PR #3 returning Unavailable and PR #4 returning NotFound (not in backend.summaries).
    backend.unavailable.lock().unwrap().insert(3);

    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend.clone())),
            ..Default::default()
        }),
        None,
    );

    let tid = ThreadId::new("th-multi-ops");
    let other_tid = ThreadId::new("th-sibling-cwd");
    forge.link_thread_pr(tid.clone(), work.clone(), pr1_cached);
    forge.link_thread_pr(tid.clone(), work.clone(), pr3_merged);
    forge.link_thread_pr(tid.clone(), work.clone(), pr4_missing);
    forge.link_thread_pr(tid.clone(), work.clone(), pr2_cached);
    forge.link_thread_pr(
        other_tid.clone(),
        work.clone(),
        make_pr_summary(99, "feat/other", PullRequestState::Open, "Other Thread PR"),
    );

    // 1. git_status on branch `feat/a` matches open PR #1 (preferring open over merged PR #3,
    //    even though PR #2 is linked later).
    run_git_sync(&work, &["checkout", "-b", "feat/a"]);
    let st_a = forge.git_status(&work, Some(&tid), true).await.unwrap();
    assert_eq!(st_a.pr.as_ref().map(|p| p.number.get()), Some(1));

    // Switch to `feat/b` -> matches PR #2.
    run_git_sync(&work, &["checkout", "-b", "feat/b"]);
    let st_b = forge.git_status(&work, Some(&tid), true).await.unwrap();
    assert_eq!(st_b.pr.as_ref().map(|p| p.number.get()), Some(2));

    // 2. thread_pull_request refreshes ALL linked PRs in place without overwriting siblings,
    //    falling back to cached summaries for PR #3 (Unavailable) and PR #4 (NotFound) without
    //    failing the whole response or losing refreshed updates for PR #1 and PR #2.
    let status = forge
        .thread_pull_request(&tid, Some(work.clone()), true)
        .await
        .unwrap();
    let prs = status.pull_requests.expect("pull_requests present");
    assert_eq!(prs.len(), 4);
    // Newest link first (links were made in the order #1, #3, #4, #2).
    assert_eq!(prs[0].number.get(), 2);
    assert_eq!(prs[0].title, "PR 2 Fresh");
    assert_eq!(prs[1].number.get(), 4);
    assert_eq!(prs[1].title, "PR 4 Cached Stale");
    assert_eq!(prs[2].number.get(), 3);
    assert_eq!(prs[2].title, "PR 3 Merged");
    assert_eq!(prs[3].number.get(), 1);
    assert_eq!(prs[3].title, "PR 1 Fresh");
    // Primary is PR #2 (most recent open PR), with its detail attached.
    assert_eq!(status.pull_request.as_ref().unwrap().number.get(), 2);
    assert_eq!(
        status.detail.as_ref().and_then(|d| d.head_sha.as_deref()),
        Some("sha-2")
    );
    // Persisted links were updated in place without dropping any sibling.
    let persisted = forge.linked_thread_prs(&tid);
    assert_eq!(persisted.len(), 4);
    assert_eq!(persisted[0].summary.title, "PR 1 Fresh");
    assert_eq!(persisted[2].summary.title, "PR 4 Cached Stale");
    assert_eq!(persisted[3].summary.title, "PR 2 Fresh");

    // 3. invalidate_linked_for_cwd invalidates ALL linked PRs for the thread and same cwd.
    let mut rx = forge.subscribe_invalidations();
    forge.invalidate_linked_for_cwd(&work, Some(&tid));
    let mut invalidated_nums = Vec::new();
    while let Ok(r) = rx.try_recv() {
        invalidated_nums.push(r.number.get());
    }
    invalidated_nums.sort();
    assert_eq!(invalidated_nums, vec![1, 2, 3, 4, 99]);
}

#[tokio::test]
async fn git_branch_ops_create_checkout_delete_and_worktree_safety() {
    use super::git_actions::{CheckoutBranchInput, CreateBranchInput, DeleteBranchInput};
    use super::host::{ForgeHost, ForgeHostConfig, ForgeHostError};

    let (dir, bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );

    let main_sha = run_git_sync(&work, &["rev-parse", "HEAD"]);

    // 1. Create branch with checkout=true.
    let created = forge
        .git_create_branch(CreateBranchInput {
            cwd: work.clone(),
            branch: "feat/create-co".into(),
            start_point: None,
            checkout: true,
        })
        .await
        .unwrap();
    assert_eq!(created.branch, "feat/create-co");
    assert!(created.checked_out);
    assert_eq!(created.commit_sha, main_sha);
    assert_eq!(
        run_git_sync(&work, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feat/create-co"
    );

    // Make a commit on feat/create-co so it diverges from main.
    std::fs::write(work.join("feat.txt"), "diverged\n").unwrap();
    run_git_sync(&work, &["add", "feat.txt"]);
    run_git_sync(&work, &["commit", "-m", "feat commit"]);
    let feat_sha = run_git_sync(&work, &["rev-parse", "HEAD"]);

    // 2. Create branch with checkout=false from explicit start_point `main`.
    let created_no_co = forge
        .git_create_branch(CreateBranchInput {
            cwd: work.clone(),
            branch: "feat/no-co".into(),
            start_point: Some("main".into()),
            checkout: false,
        })
        .await
        .unwrap();
    assert_eq!(created_no_co.branch, "feat/no-co");
    assert!(!created_no_co.checked_out);
    assert_eq!(created_no_co.commit_sha, main_sha);
    assert_eq!(
        run_git_sync(&work, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feat/create-co"
    );

    // 3. Duplicate branch refusal & option-like ref refusal.
    assert!(matches!(
        forge
            .git_create_branch(CreateBranchInput {
                cwd: work.clone(),
                branch: "feat/no-co".into(),
                start_point: None,
                checkout: false,
            })
            .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert!(matches!(
        forge
            .git_create_branch(CreateBranchInput {
                cwd: work.clone(),
                branch: "--evil".into(),
                start_point: None,
                checkout: false,
            })
            .await,
        Err(ForgeHostError::InvalidRequest(_))
    ));

    // 4. Unborn HEAD refusal when creating without start_point.
    let unborn = dir.path().join("unborn");
    std::fs::create_dir_all(&unborn).unwrap();
    run_git_sync(&unborn, &["init", "--initial-branch=main"]);
    assert!(matches!(
        forge
            .git_create_branch(CreateBranchInput {
                cwd: unborn,
                branch: "feat/unborn".into(),
                start_point: None,
                checkout: true,
            })
            .await,
        Err(ForgeHostError::Precondition(_))
    ));

    // 5. Checkout local branch `main`.
    let switched = forge
        .git_checkout_branch(CheckoutBranchInput {
            cwd: work.clone(),
            branch: "main".into(),
        })
        .await
        .unwrap();
    assert_eq!(switched.branch, "main");
    assert_eq!(switched.upstream_ref.as_deref(), Some("origin/main"));
    assert_eq!(switched.commit_sha, main_sha);

    // 6. Push a branch to bare origin, delete local copy, then checkout `origin/remote-only` ->
    //    materializes local `remote-only` tracking `origin/remote-only`.
    run_git_sync(&work, &["checkout", "-b", "remote-only"]);
    std::fs::write(work.join("remote.txt"), "from remote\n").unwrap();
    run_git_sync(&work, &["add", "remote.txt"]);
    run_git_sync(&work, &["commit", "-m", "remote commit"]);
    let remote_sha = run_git_sync(&work, &["rev-parse", "HEAD"]);
    run_git_sync(&work, &["push", "origin", "remote-only"]);
    run_git_sync(&work, &["checkout", "main"]);
    run_git_sync(&work, &["branch", "-D", "remote-only"]);
    assert_eq!(
        run_git_sync(&bare, &["rev-parse", "refs/heads/remote-only"]),
        remote_sha
    );

    let tracked = forge
        .git_checkout_branch(CheckoutBranchInput {
            cwd: work.clone(),
            branch: "origin/remote-only".into(),
        })
        .await
        .unwrap();
    assert_eq!(tracked.branch, "remote-only");
    assert_eq!(tracked.upstream_ref.as_deref(), Some("origin/remote-only"));
    assert_eq!(tracked.commit_sha, remote_sha);

    // Calling checkout on `origin/remote-only` again when local `remote-only` already exists
    // switches to the existing local branch cleanly.
    run_git_sync(&work, &["checkout", "main"]);
    let switched_again = forge
        .git_checkout_branch(CheckoutBranchInput {
            cwd: work.clone(),
            branch: "origin/remote-only".into(),
        })
        .await
        .unwrap();
    assert_eq!(switched_again.branch, "remote-only");

    // 7. Linked worktree safety: checkout and delete refuse branch checked out in another worktree.
    let wt = dir.path().join("linked-wt");
    run_git_sync(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "wt-busy",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    let wt_co_err = forge
        .git_checkout_branch(CheckoutBranchInput {
            cwd: work.clone(),
            branch: "wt-busy".into(),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&wt_co_err, ForgeHostError::Precondition(msg) if msg.contains("worktree")),
        "{wt_co_err:?}"
    );
    let wt_del_err = forge
        .git_delete_branch(DeleteBranchInput {
            cwd: work.clone(),
            branch: "wt-busy".into(),
            force: true,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&wt_del_err, ForgeHostError::Precondition(msg) if msg.contains("worktree")),
        "{wt_del_err:?}"
    );

    // 8. Delete safety checks:
    //    - refuse deleting default branch (`main`) even when not current and force=true
    let def_err = forge
        .git_delete_branch(DeleteBranchInput {
            cwd: work.clone(),
            branch: "main".into(),
            force: true,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&def_err, ForgeHostError::Precondition(msg) if msg.contains("default branch")),
        "{def_err:?}"
    );
    //    - refuse deleting current branch (`remote-only`)
    let cur_err = forge
        .git_delete_branch(DeleteBranchInput {
            cwd: work.clone(),
            branch: "remote-only".into(),
            force: true,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&cur_err, ForgeHostError::Precondition(msg) if msg.contains("currently checked-out")),
        "{cur_err:?}"
    );
    //    - delete merged branch (`feat/no-co`) with force=false succeeds
    run_git_sync(&work, &["checkout", "main"]);
    let del_merged = forge
        .git_delete_branch(DeleteBranchInput {
            cwd: work.clone(),
            branch: "feat/no-co".into(),
            force: false,
        })
        .await
        .unwrap();
    assert_eq!(del_merged.branch, "feat/no-co");
    assert!(!del_merged.forced);
    assert_eq!(del_merged.deleted_sha, main_sha);
    //    - refuse unmerged branch (`feat/create-co`) when force=false (Precondition)
    let unmerged_err = forge
        .git_delete_branch(DeleteBranchInput {
            cwd: work.clone(),
            branch: "feat/create-co".into(),
            force: false,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&unmerged_err, ForgeHostError::Precondition(msg) if msg.contains("not fully merged")),
        "{unmerged_err:?}"
    );
    //    - delete unmerged branch (`feat/create-co`) when force=true succeeds
    let del_forced = forge
        .git_delete_branch(DeleteBranchInput {
            cwd: work.clone(),
            branch: "feat/create-co".into(),
            force: true,
        })
        .await
        .unwrap();
    assert_eq!(del_forced.branch, "feat/create-co");
    assert!(del_forced.forced);
    assert_eq!(del_forced.deleted_sha, feat_sha);
    //    - non-existent branch -> NotFound
    assert!(matches!(
        forge
            .git_delete_branch(DeleteBranchInput {
                cwd: work.clone(),
                branch: "does-not-exist".into(),
                force: false,
            })
            .await,
        Err(ForgeHostError::NotFound(_))
    ));
    //    - invalid ref / non-repo refusal
    assert!(matches!(
        forge
            .git_checkout_branch(CheckoutBranchInput {
                cwd: work.clone(),
                branch: "--bad".into(),
            })
            .await,
        Err(ForgeHostError::InvalidRequest(_))
    ));
    let plain = tempfile::tempdir().unwrap();
    assert!(matches!(
        forge
            .git_checkout_branch(CheckoutBranchInput {
                cwd: plain.path().to_path_buf(),
                branch: "main".into(),
            })
            .await,
        Err(ForgeHostError::Precondition(_))
    ));
}

#[tokio::test]
async fn thread_pull_request_discovers_additional_open_prs_even_when_siblings_are_already_linked() {
    use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    struct MultiOpenPrDriver {
        by_branch: std::sync::Mutex<HashMap<String, Vec<PullRequestSummary>>>,
    }

    #[async_trait]
    impl ForgePrDriver for MultiOpenPrDriver {
        async fn check_ready(&self, _cwd: &std::path::Path) -> Result<(), GitActionError> {
            Ok(())
        }

        async fn find_open_pr(
            &self,
            _cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            Ok(self
                .by_branch
                .lock()
                .unwrap()
                .get(head_branch)
                .and_then(|v| v.first().cloned()))
        }

        async fn find_open_prs(
            &self,
            _cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Vec<PullRequestSummary>, GitActionError> {
            Ok(self
                .by_branch
                .lock()
                .unwrap()
                .get(head_branch)
                .cloned()
                .unwrap_or_default())
        }

        async fn create_pr(
            &self,
            _cwd: &std::path::Path,
            _input: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            Err(GitActionError::Unavailable("not used".into()))
        }
    }

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();

    // Push a second branch `feat/stack` so it has an upstream tracking ref.
    run_git_sync(&work, &["checkout", "-b", "feat/stack"]);
    std::fs::write(work.join("stack.txt"), "stacked\n").unwrap();
    run_git_sync(&work, &["add", "stack.txt"]);
    run_git_sync(&work, &["commit", "-m", "stack commit"]);
    run_git_sync(&work, &["push", "-u", "origin", "feat/stack"]);

    // Thread already has two linked PRs: PR #1 (open on feat/base) and PR #2 (merged on feat/stack).
    let mut pr1 = make_pr_summary(1, "feat/base", PullRequestState::Open, "Base PR");
    pr1.additions = Some(42);
    let pr2_merged = make_pr_summary(2, "feat/stack", PullRequestState::Merged, "Old Merged PR");

    // Two new open PRs exist on `feat/stack` (e.g., targeting different bases).
    let pr3 = make_pr_summary(3, "feat/stack", PullRequestState::Open, "Stack PR Main");
    let mut pr4 = make_pr_summary(4, "feat/stack", PullRequestState::Open, "Stack PR Release");
    pr4.base_branch = "release/1.0".into();

    let mut pr3_fresh = pr3.clone();
    pr3_fresh.title = "Stack PR Main Fresh".into();
    let mut pr4_fresh = pr4.clone();
    pr4_fresh.title = "Stack PR Release Fresh".into();

    let driver = Arc::new(MultiOpenPrDriver {
        by_branch: std::sync::Mutex::new(HashMap::from([(
            "feat/stack".to_owned(),
            vec![pr3.clone(), pr4.clone()],
        )])),
    });
    let backend = MultiPrBackend::new(vec![
        pr1.clone(),
        pr2_merged.clone(),
        pr3_fresh.clone(),
        pr4_fresh.clone(),
    ]);

    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend)),
            pr_driver: Some(driver.clone()),
            ..Default::default()
        }),
        None,
    );

    let tid = ThreadId::new("th-multi-discover");
    forge.link_thread_pr(tid.clone(), work.clone(), pr1.clone());
    forge.link_thread_pr(tid.clone(), work.clone(), pr2_merged.clone());

    // 1. thread_pull_request(refresh=true) discovers BOTH #3 and #4 even though #1 and #2 are
    //    already linked, preserves #1 and #2, and refreshes all four.
    let status = forge
        .thread_pull_request(&tid, Some(work.clone()), true)
        .await
        .unwrap();
    let prs = status.pull_requests.expect("pull_requests present");
    let nums: Vec<u32> = prs.iter().map(|p| p.number.get()).collect();
    assert_eq!(nums, vec![4, 3, 2, 1], "newest link first");
    assert_eq!(prs[3].additions, Some(42));
    assert_eq!(prs[1].title, "Stack PR Main Fresh");
    assert_eq!(prs[0].title, "Stack PR Release Fresh");
    assert_eq!(status.pull_request.as_ref().unwrap().number.get(), 4);

    // 2. git_status on a branch that only has a merged linked PR still discovers a newly opened PR.
    let tid2 = ThreadId::new("th-merged-then-open");
    forge.link_thread_pr(tid2.clone(), work.clone(), pr2_merged);
    let gs = forge.git_status(&work, Some(&tid2), true).await.unwrap();
    assert_eq!(gs.pr.as_ref().map(|p| p.number.get()), Some(3));
    let linked_tid2: Vec<u32> = forge
        .linked_thread_prs(&tid2)
        .into_iter()
        .map(|l| l.summary.number.get())
        .collect();
    assert_eq!(linked_tid2, vec![2, 3, 4]);
}

#[tokio::test]
async fn thread_pull_request_fetches_linked_prs_with_bounded_concurrency_and_stable_order() {
    use std::collections::HashSet;

    use super::host::{ForgeHost, ForgeHostConfig, THREAD_PR_FETCH_CONCURRENCY};
    use goat2_contracts::ThreadId;

    struct BoundedConcurrencyBackend {
        summaries: HashMap<u32, PullRequestSummary>,
        unavailable: HashSet<u32>,
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        reached_bound: AtomicBool,
        gate: tokio::sync::Notify,
    }

    #[async_trait]
    impl ForgeBackend for BoundedConcurrencyBackend {
        async fn read_pull_request(
            &self,
            request: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Ok(self.read_detail(request).await?.summary)
        }

        async fn read_detail(
            &self,
            request: &PullRequestRef,
        ) -> Result<protocol::PullRequestDetail, ForgeBackendError> {
            let num = request.number.get();
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);

            // Wait until THREAD_PR_FETCH_CONCURRENCY requests are simultaneously in flight.
            // A serial N+1 loop can only ever reach in_flight == 1 and will time out and fail.
            if !self.reached_bound.load(Ordering::SeqCst) {
                if now >= THREAD_PR_FETCH_CONCURRENCY {
                    self.reached_bound.store(true, Ordering::SeqCst);
                    self.gate.notify_waiters();
                } else {
                    let notified = self.gate.notified();
                    if !self.reached_bound.load(Ordering::SeqCst) {
                        let _ = tokio::time::timeout(Duration::from_secs(2), notified).await;
                    }
                }
            }

            // Hold briefly so any violation of the concurrency bound would be observed.
            tokio::time::sleep(Duration::from_millis(15)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);

            if self.unavailable.contains(&num) {
                return Err(Box::new(ForgeError::Unavailable));
            }
            let summary = self
                .summaries
                .get(&num)
                .cloned()
                .ok_or_else(|| Box::new(ForgeError::NotFound) as ForgeBackendError)?;
            Ok(protocol::PullRequestDetail {
                merge_queue: None,
                merge_queue_removal: None,
                closing_issues: None,
                maintainer_can_modify: None,
                can_edit_maintainer_edits: None,
                summary,
                body: Some(format!("Body {num}")),
                head_sha: Some(format!("sha-{num}")),
                reviewers: None,
                checks: None,
                merge_state_status: None,
                behind_by: None,
                merge_capabilities: None,
            })
        }
    }

    let data = tempfile::tempdir().unwrap();
    let cwd = data.path().to_path_buf();
    let total_prs: u32 = 10;

    let mut summaries = HashMap::new();
    for num in 1..=total_prs {
        // Leave PR #7 missing (NotFound) to prove partial-error fallback under concurrency.
        if num != 7 {
            summaries.insert(
                num,
                make_pr_summary(
                    num,
                    &format!("feat/pr-{num}"),
                    PullRequestState::Open,
                    &format!("PR {num} Fresh"),
                ),
            );
        }
    }
    let backend = Arc::new(BoundedConcurrencyBackend {
        summaries,
        unavailable: HashSet::from([4]),
        in_flight: AtomicUsize::new(0),
        max_in_flight: AtomicUsize::new(0),
        reached_bound: AtomicBool::new(false),
        gate: tokio::sync::Notify::new(),
    });

    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend.clone())),
            ..Default::default()
        }),
        None,
    );
    let tid = ThreadId::new("th-concurrent-prs");
    for num in 1..=total_prs {
        forge.link_thread_pr(
            tid.clone(),
            cwd.clone(),
            make_pr_summary(
                num,
                &format!("feat/pr-{num}"),
                PullRequestState::Open,
                &format!("PR {num} Cached"),
            ),
        );
    }

    let status = forge.thread_pull_request(&tid, None, true).await.unwrap();
    let max_seen = backend.max_in_flight.load(Ordering::SeqCst);
    assert!(
        backend.reached_bound.load(Ordering::SeqCst),
        "expected concurrent execution reaching bound {THREAD_PR_FETCH_CONCURRENCY}, saw max {max_seen}"
    );
    assert_eq!(
        max_seen, THREAD_PR_FETCH_CONCURRENCY,
        "concurrency must be strictly bounded to {THREAD_PR_FETCH_CONCURRENCY}"
    );

    let prs = status.pull_requests.expect("pull_requests present");
    assert_eq!(prs.len(), total_prs as usize);
    for (idx, pr) in prs.iter().enumerate() {
        let num = total_prs - idx as u32;
        assert_eq!(
            pr.number.get(),
            num,
            "linked pull requests are listed newest link first"
        );
        if num == 4 || num == 7 {
            assert_eq!(pr.title, format!("PR {num} Cached"));
        } else {
            assert_eq!(pr.title, format!("PR {num} Fresh"));
        }
    }
    assert_eq!(
        status.pull_request.as_ref().unwrap().number.get(),
        total_prs
    );
    assert_eq!(
        status.detail.as_ref().and_then(|d| d.head_sha.as_deref()),
        Some("sha-10")
    );
}

#[tokio::test]
async fn git_status_caches_discovery_after_merged_pr_and_invalidates_on_push() {
    use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError, StackedActionInput};
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::{GitStackedAction, ThreadId};

    struct CountingPrDriver {
        calls: AtomicUsize,
        prs: std::sync::Mutex<HashMap<String, Vec<PullRequestSummary>>>,
    }

    #[async_trait]
    impl ForgePrDriver for CountingPrDriver {
        async fn check_ready(&self, _cwd: &std::path::Path) -> Result<(), GitActionError> {
            Ok(())
        }

        async fn find_open_pr(
            &self,
            cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            Ok(self
                .find_open_prs(cwd, head_branch)
                .await?
                .into_iter()
                .next())
        }

        async fn find_open_prs(
            &self,
            _cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Vec<PullRequestSummary>, GitActionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .prs
                .lock()
                .unwrap()
                .get(head_branch)
                .cloned()
                .unwrap_or_default())
        }

        async fn create_pr(
            &self,
            _cwd: &std::path::Path,
            _input: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            Err(GitActionError::Unavailable("not used".into()))
        }
    }

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    run_git_sync(&work, &["checkout", "-b", "feat/merged-watch"]);
    std::fs::write(work.join("m.txt"), "rev1\n").unwrap();
    run_git_sync(&work, &["add", "m.txt"]);
    run_git_sync(&work, &["commit", "-m", "rev1"]);
    run_git_sync(&work, &["push", "-u", "origin", "feat/merged-watch"]);

    let driver = Arc::new(CountingPrDriver {
        calls: AtomicUsize::new(0),
        prs: std::sync::Mutex::new(HashMap::new()),
    });
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver.clone()),
            ..Default::default()
        }),
        None,
    );
    let tid = ThreadId::new("th-cache-merged");
    let merged = make_pr_summary(
        11,
        "feat/merged-watch",
        PullRequestState::Merged,
        "Merged PR #11",
    );
    forge.link_thread_pr(tid.clone(), work.clone(), merged);

    // 1. Repeated git_status calls on a merged branch hit the discovery TTL cache (only 1 driver
    //    invocation across 3 polls) and continue returning the merged PR summary.
    for _ in 0..3 {
        let gs = forge.git_status(&work, Some(&tid), true).await.unwrap();
        assert_eq!(gs.pr.as_ref().map(|p| p.number.get()), Some(11));
    }
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        1,
        "empty discovery result must be cached across repeated git_status ticks"
    );

    // 2. A push invalidates the discovery cache so a newly opened PR is discovered immediately.
    let reopened = make_pr_summary(
        12,
        "feat/merged-watch",
        PullRequestState::Open,
        "Follow-up PR #12",
    );
    driver
        .prs
        .lock()
        .unwrap()
        .insert("feat/merged-watch".into(), vec![reopened]);

    std::fs::write(work.join("m.txt"), "v2\n").unwrap();
    run_git_sync(&work, &["add", "m.txt"]);
    run_git_sync(&work, &["commit", "-m", "v2"]);
    forge
        .git_run_action(
            StackedActionInput {
                cwd: work.clone(),
                action: GitStackedAction::Push,
                commit_message: None,
                feature_branch: false,
                branch_name: None,
                file_paths: None,
                pr_title: None,
                pr_body: None,
                pr_base_branch: None,
                pr_template_path: None,
                pr_target_parent: false,
                validated_fork_target: None,
                pr_draft: false,
            },
            Some(tid.clone()),
        )
        .await
        .unwrap();

    let gs_after = forge.git_status(&work, Some(&tid), true).await.unwrap();
    assert_eq!(gs_after.pr.as_ref().map(|p| p.number.get()), Some(12));
    assert_eq!(driver.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn thread_pull_request_does_not_auto_link_prs_from_unrelated_branch() {
    use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    struct BranchDriver {
        calls: AtomicUsize,
        by_branch: HashMap<String, Vec<PullRequestSummary>>,
    }

    #[async_trait]
    impl ForgePrDriver for BranchDriver {
        async fn check_ready(&self, _cwd: &std::path::Path) -> Result<(), GitActionError> {
            Ok(())
        }

        async fn find_open_pr(
            &self,
            cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            Ok(self
                .find_open_prs(cwd, head_branch)
                .await?
                .into_iter()
                .next())
        }

        async fn find_open_prs(
            &self,
            _cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Vec<PullRequestSummary>, GitActionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.by_branch.get(head_branch).cloned().unwrap_or_default())
        }

        async fn create_pr(
            &self,
            _cwd: &std::path::Path,
            _input: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            Err(GitActionError::Unavailable("not used".into()))
        }
    }

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();

    // Check out an unrelated branch with an upstream tracking ref in the shared repo root.
    run_git_sync(&work, &["checkout", "-b", "feat/unrelated"]);
    std::fs::write(work.join("u.txt"), "unrelated\n").unwrap();
    run_git_sync(&work, &["add", "u.txt"]);
    run_git_sync(&work, &["commit", "-m", "unrelated commit"]);
    run_git_sync(&work, &["push", "-u", "origin", "feat/unrelated"]);

    let pr_a = make_pr_summary(21, "feat/a", PullRequestState::Open, "Thread A PR");
    let pr_unrelated = make_pr_summary(
        99,
        "feat/unrelated",
        PullRequestState::Open,
        "Unrelated Branch PR",
    );

    let driver = Arc::new(BranchDriver {
        calls: AtomicUsize::new(0),
        by_branch: HashMap::from([("feat/unrelated".to_owned(), vec![pr_unrelated])]),
    });
    let backend = MultiPrBackend::new(vec![pr_a.clone()]);
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend)),
            pr_driver: Some(driver.clone()),
            ..Default::default()
        }),
        None,
    );

    let tid = ThreadId::new("th-scoped-branch");
    forge.link_thread_pr(tid.clone(), work.clone(), pr_a);

    // Refreshing `th-scoped-branch` while `feat/unrelated` is checked out must NOT call discovery
    // or auto-link PR #99 onto `th-scoped-branch`.
    let status = forge
        .thread_pull_request(&tid, Some(work.clone()), true)
        .await
        .unwrap();
    let nums: Vec<u32> = status
        .pull_requests
        .expect("pull_requests")
        .into_iter()
        .map(|p| p.number.get())
        .collect();
    assert_eq!(nums, vec![21]);
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        0,
        "must not query discovery for an unrelated checked-out branch"
    );
    assert_eq!(forge.linked_thread_prs(&tid).len(), 1);
}

#[tokio::test]
async fn git_status_local_never_blocks_on_slow_pr_driver_and_coalesces_concurrent_pr_reads() {
    use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    struct DelayedPrDriver {
        calls: AtomicUsize,
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
        pr: PullRequestSummary,
    }

    #[async_trait]
    impl ForgePrDriver for DelayedPrDriver {
        async fn check_ready(&self, _cwd: &std::path::Path) -> Result<(), GitActionError> {
            Ok(())
        }
        async fn find_open_pr(
            &self,
            cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            Ok(self
                .find_open_prs(cwd, head_branch)
                .await?
                .into_iter()
                .next())
        }
        async fn find_open_prs(
            &self,
            _cwd: &std::path::Path,
            _head_branch: &str,
        ) -> Result<Vec<PullRequestSummary>, GitActionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_waiters();
            self.release.notified().await;
            Ok(vec![self.pr.clone()])
        }
        async fn create_pr(
            &self,
            _cwd: &std::path::Path,
            _input: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            Err(GitActionError::Unavailable("not used".into()))
        }
    }

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    run_git_sync(&work, &["checkout", "-b", "feat/local-first"]);
    std::fs::write(work.join("demo.txt"), "line1\nline2\n").unwrap();
    run_git_sync(&work, &["add", "demo.txt"]);
    run_git_sync(&work, &["commit", "-m", "demo"]);
    run_git_sync(&work, &["push", "-u", "origin", "feat/local-first"]);
    // Create an uncommitted local edit so Changes counts are non-zero.
    std::fs::write(work.join("demo.txt"), "line1\nline2\nline3\n").unwrap();

    let driver = Arc::new(DelayedPrDriver {
        calls: AtomicUsize::new(0),
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        pr: make_pr_summary(42, "feat/local-first", PullRequestState::Open, "Delayed PR"),
    });
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver.clone()),
            ..Default::default()
        }),
        None,
    );

    // Start two concurrent PR-inclusive reads (simulating BranchToolbar + GitActionsControl).
    let tid = ThreadId::new("th-coalesce");
    let started = driver.started.notified();
    let f1 = forge.clone();
    let w1 = work.clone();
    let t1 = tokio::spawn(async move { f1.git_status(&w1, None, true).await });
    started.await;
    let f2 = forge.clone();
    let w2 = work.clone();
    let tid_c = tid.clone();
    let t2 = tokio::spawn(async move { f2.git_status(&w2, Some(&tid_c), true).await });

    // While PR lookup is blocked, a local-only read (include_pr: false) completes immediately.
    let local = tokio::time::timeout(
        Duration::from_secs(5),
        forge.git_status(&work, Some(&tid), false),
    )
    .await
    .expect("local git_status must not wait on blocked PR lookup")
    .unwrap();
    assert_eq!(local.ref_name.as_deref(), Some("feat/local-first"));
    assert_eq!(local.working_tree.insertions, 1);
    assert_eq!(local.working_tree.deletions, 0);
    assert!(local.pr.is_none());

    // Release the single in-flight PR lookup; both concurrent callers share the one driver call.
    tokio::task::yield_now().await;
    driver.release.notify_waiters();
    let r1 = t1.await.unwrap().unwrap();
    let r2 = t2.await.unwrap().unwrap();
    assert_eq!(r1.pr.as_ref().map(|p| p.number.get()), Some(42));
    assert_eq!(r2.pr.as_ref().map(|p| p.number.get()), Some(42));
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        1,
        "concurrent panel reads must coalesce into a single gh pr list call"
    );
}

#[tokio::test]
async fn discovery_cache_serves_thread_switches_handles_gh_failure_and_invalidates_on_branch_change_and_refresh()
 {
    use super::git_actions::{CheckoutBranchInput, CreatePrInput, ForgePrDriver, GitActionError};
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    struct ScriptedPrDriver {
        calls: AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
        prs: std::sync::Mutex<Vec<PullRequestSummary>>,
    }

    #[async_trait]
    impl ForgePrDriver for ScriptedPrDriver {
        async fn check_ready(&self, _cwd: &std::path::Path) -> Result<(), GitActionError> {
            Ok(())
        }
        async fn find_open_pr(
            &self,
            cwd: &std::path::Path,
            head_branch: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            Ok(self
                .find_open_prs(cwd, head_branch)
                .await?
                .into_iter()
                .next())
        }
        async fn find_open_prs(
            &self,
            _cwd: &std::path::Path,
            _head_branch: &str,
        ) -> Result<Vec<PullRequestSummary>, GitActionError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(GitActionError::Unavailable("gh not logged in".into()));
            }
            Ok(self.prs.lock().unwrap().clone())
        }
        async fn create_pr(
            &self,
            _cwd: &std::path::Path,
            _input: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            Err(GitActionError::Unavailable("not used".into()))
        }
    }

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    run_git_sync(&work, &["checkout", "-b", "feat/cache-test"]);
    std::fs::write(work.join("c.txt"), "hello\n").unwrap();
    run_git_sync(&work, &["add", "c.txt"]);
    run_git_sync(&work, &["commit", "-m", "init"]);
    run_git_sync(&work, &["push", "-u", "origin", "feat/cache-test"]);

    let pr50 = make_pr_summary(50, "feat/cache-test", PullRequestState::Open, "PR #50");
    let driver = Arc::new(ScriptedPrDriver {
        calls: AtomicUsize::new(0),
        fail: std::sync::atomic::AtomicBool::new(true),
        prs: std::sync::Mutex::new(vec![pr50.clone()]),
    });
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver.clone()),
            ..Default::default()
        }),
        None,
    );

    // 1. Failing gh never fails local git_status and is NOT cached.
    let failed = forge.git_status(&work, None, true).await.unwrap();
    assert_eq!(failed.ref_name.as_deref(), Some("feat/cache-test"));
    assert!(failed.pr.is_none());
    assert_eq!(driver.calls.load(Ordering::SeqCst), 1);

    // 2. Recovery succeeds and populates the 60s per-branch cache; switching threads hits cache.
    driver.fail.store(false, Ordering::SeqCst);
    let first_ok = forge
        .git_status(&work, Some(&ThreadId::new("th-a")), true)
        .await
        .unwrap();
    assert_eq!(first_ok.pr.as_ref().map(|p| p.number.get()), Some(50));
    assert_eq!(driver.calls.load(Ordering::SeqCst), 2);

    let second_thread = forge
        .git_status(&work, Some(&ThreadId::new("th-b")), true)
        .await
        .unwrap();
    assert_eq!(second_thread.pr.as_ref().map(|p| p.number.get()), Some(50));
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        2,
        "switching threads on the same branch must reuse cached PR discovery"
    );

    // 3. Branch change invalidates the discovery cache.
    forge
        .git_checkout_branch(CheckoutBranchInput {
            cwd: work.clone(),
            branch: "main".into(),
        })
        .await
        .unwrap();
    forge
        .git_checkout_branch(CheckoutBranchInput {
            cwd: work.clone(),
            branch: "feat/cache-test".into(),
        })
        .await
        .unwrap();
    let _after_branch = forge.git_status(&work, None, true).await.unwrap();
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        3,
        "branch switch must invalidate discovery cache"
    );

    // 4. Explicit refresh via thread_pull_request(..., refresh: true) bypasses the cache.
    let pr51 = make_pr_summary(51, "feat/cache-test", PullRequestState::Open, "PR #51");
    driver.prs.lock().unwrap().push(pr51);
    let refreshed = forge
        .thread_pull_request(&ThreadId::new("th-a"), Some(work.clone()), true)
        .await
        .unwrap();
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        4,
        "explicit refresh must invalidate discovery cache"
    );
    let nums: Vec<u32> = refreshed
        .pull_requests
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.number.get())
        .collect();
    assert!(nums.contains(&50) && nums.contains(&51), "{nums:?}");
}

#[tokio::test]
async fn read_git_status_handles_clean_tree_untracked_dirs_and_scoped_numstat_from_subdir() {
    use super::git_actions::read_git_status;
    use crate::worktree::git::Git;

    let (_dir, _bare, work) = init_test_repo_with_origin();
    let git = Git::default();

    // 1. Clean tree skips diff-index and reports zero changes.
    let clean = read_git_status(&git, &work).await.unwrap();
    assert!(clean.is_repo);
    assert!(!clean.has_working_tree_changes);
    assert_eq!(clean.working_tree.insertions, 0);
    assert_eq!(clean.working_tree.deletions, 0);
    assert!(clean.working_tree.files.is_empty());

    // 2. Untracked directory stays collapsed (--untracked-files=normal) and skips diff-index.
    let untracked = work.join("untracked_dir");
    std::fs::create_dir_all(&untracked).unwrap();
    std::fs::write(untracked.join("one.txt"), "1\n").unwrap();
    std::fs::write(untracked.join("two.txt"), "2\n").unwrap();
    let with_untracked = read_git_status(&git, &work).await.unwrap();
    assert!(with_untracked.has_working_tree_changes);
    assert_eq!(with_untracked.working_tree.insertions, 0);
    assert_eq!(with_untracked.working_tree.deletions, 0);
    assert_eq!(
        with_untracked
            .working_tree
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["untracked_dir/"]
    );

    // 3. Modified tracked files (including glob characters) queried from a subdirectory
    //    report accurate numstat via scoped `--literal-pathspecs diff-index`.
    let sub = work.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(work.join("glob[1].txt"), "alpha\nbeta\n").unwrap();
    run_git_sync(&work, &["add", "glob[1].txt"]);
    run_git_sync(&work, &["commit", "-m", "add glob file"]);
    std::fs::write(work.join("glob[1].txt"), "alpha\ngamma\ndelta\n").unwrap();

    let from_sub = read_git_status(&git, &sub).await.unwrap();
    assert_eq!(from_sub.working_tree.insertions, 2);
    assert_eq!(from_sub.working_tree.deletions, 1);
    let glob_entry = from_sub
        .working_tree
        .files
        .iter()
        .find(|f| f.path == "glob[1].txt")
        .expect("glob[1].txt entry");
    assert_eq!(glob_entry.insertions, 2);
    assert_eq!(glob_entry.deletions, 1);
}

#[test]
fn should_scope_diff_index_enforces_both_path_count_and_windows_byte_budget() {
    use super::git_actions::should_scope_diff_index;
    use std::collections::BTreeSet;

    assert!(!should_scope_diff_index(&BTreeSet::new()));

    let small: BTreeSet<String> = (0..10).map(|i| format!("src/file_{i}.rs")).collect();
    assert!(should_scope_diff_index(&small));

    // Fewer than 256 paths, but long paths exceeding the 16 KiB command-line byte budget.
    let long_paths: BTreeSet<String> = (0..100)
        .map(|i| format!("{}/file_{i:03}.rs", "a".repeat(180)))
        .collect();
    assert!(!should_scope_diff_index(&long_paths));

    // Short paths exceeding the 256-path count cap.
    let too_many: BTreeSet<String> = (0..257).map(|i| format!("f{i}")).collect();
    assert!(!should_scope_diff_index(&too_many));
}
#[test]
fn pr_read_operations_are_distinct() {
    let timeline = PrReadParams::Timeline.operation();
    let diff = PrReadParams::Diff {
        cursor: None,
        commit: None,
        path: None,
        revision: None,
    }
    .operation();
    let contents = PrReadParams::Contents {
        commit: None,
        change_type: "change".into(),
        old_path: "a".into(),
        new_path: "a".into(),
    }
    .operation();
    assert_ne!(timeline, diff);
    assert_ne!(timeline, contents);
    assert_ne!(diff, contents);
    assert_ne!(timeline, ForgeOperation::PullRequestActivity);
}

#[cfg(unix)]
#[tokio::test]
async fn git_init_runs_only_on_the_folder_it_was_given_resolved() {
    use super::host::{ForgeHost, ForgeHostConfig, ForgeHostError};
    // H27 review P2: the caller validated a resolved folder; a path that resolves elsewhere now (a symlink
    // swapped after the check) must not get a .git.
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let err = forge.git_init(link.clone()).await.unwrap_err();
    assert!(
        matches!(&err, ForgeHostError::Precondition(msg) if msg.contains("changed")),
        "{err:?}"
    );
    assert!(
        !real.join(".git").exists(),
        "git init ran through the symlink"
    );
    let resolved = std::fs::canonicalize(&real).unwrap();
    forge.git_init(resolved).await.unwrap();
    assert!(real.join(".git").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_git_init_keeps_the_repository_lock_until_its_git_is_gone() {
    use super::host::{ForgeHost, ForgeHostConfig};
    use std::os::unix::fs::PermissionsExt;
    // H27 review P2: like worktree admin.rs, a cancelled init lets go of the repository lock only once its
    // git has exited, so the next write never overlaps a dying git init.
    let dir = tempfile::tempdir().unwrap();
    let work = std::fs::canonicalize(dir.path()).unwrap().join("work");
    std::fs::create_dir(&work).unwrap();
    let pid_file = dir.path().join("pid");
    let fake = dir.path().join("fake-git");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nif [ \"$1\" = rev-parse ]; then echo 'fatal: not a git repository (or any of the parent directories): .git' >&2; exit 128; fi\necho $$ > '{0}.tmp'; mv '{0}.tmp' '{0}'\nexec sleep 30\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            git: crate::worktree::git::Git::new(&fake),
            ..Default::default()
        }),
        None,
    );
    let run = forge.git_init(work.clone());
    // Cancel once the fake git proved it started (bounded wait, no fixed sleep before the deadline).
    let started = async {
        for _ in 0..400 {
            if pid_file.exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("the fake git never started");
    };
    tokio::select! {
        _ = run => panic!("the fake git does not finish"),
        () = started => {}
    }
    let lock = forge.repo_lock_for_tests(work.join(".git"));
    assert!(
        lock.try_lock().is_err(),
        "the repository lock was free the moment git init was cancelled"
    );
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _next = tokio::time::timeout(std::time::Duration::from_secs(20), lock.lock())
        .await
        .expect("the lock comes back once git is gone");
    // SAFETY: signal 0 only checks whether the process still exists (a zombie counts).
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    assert!(
        !alive,
        "the next write got the lock while git {pid} was still there"
    );
}

/// The thread's linked pull requests reach clients newest first (most recently linked at index 0), while
/// the primary stays the newest open one (devlog 2026-12-09-pr-card-modifier-click-external-browser).
#[tokio::test]
async fn thread_pull_request_lists_linked_prs_newest_first() {
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;

    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let cwd = repo.path().to_path_buf();
    let tid = ThreadId::new("th-newest-first");
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    for (number, state) in [
        (4242, PullRequestState::Merged),
        (4300, PullRequestState::Open),
        (4365, PullRequestState::Merged),
    ] {
        forge.link_thread_pr(
            tid.clone(),
            cwd.clone(),
            make_pr_summary(
                number,
                &format!("feat/{number}"),
                state,
                &format!("PR {number}"),
            ),
        );
    }

    let status = forge.thread_pull_request(&tid, None, false).await.unwrap();
    let numbers: Vec<u32> = status
        .pull_requests
        .expect("pull_requests present")
        .iter()
        .map(|pr| pr.number.get())
        .collect();
    assert_eq!(numbers, vec![4365, 4300, 4242]);
    assert_eq!(status.pull_request.map(|pr| pr.number.get()), Some(4300));

    // Re-linking an unlinked pull request makes it the newest link.
    let reference = goat2_contracts::PullRequestRef {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(4242).unwrap(),
    };
    assert!(forge.unlink_thread_pr(&tid, &reference).unwrap());
    forge.link_thread_pr(
        tid.clone(),
        cwd.clone(),
        make_pr_summary(4242, "feat/4242", PullRequestState::Merged, "PR 4242"),
    );
    let status = forge.thread_pull_request(&tid, None, false).await.unwrap();
    let numbers: Vec<u32> = status
        .pull_requests
        .expect("pull_requests present")
        .iter()
        .map(|pr| pr.number.get())
        .collect();
    assert_eq!(numbers, vec![4242, 4365, 4300]);
}

/// A sweep that had to read from the data folder must not move the link there: the cleanup after a merge and later
/// actions find the checkout by it.
#[cfg(unix)]
#[tokio::test]
async fn a_read_from_the_data_folder_keeps_the_checkout_of_a_link_on_an_external_volume() {
    use super::host::{ForgeHost, ForgeHostConfig};
    use goat2_contracts::ThreadId;
    use goat2_engine_api::external_volume::test_hooks::{Access, mount};

    let data = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let checkout = disk.path().join("w");
    std::fs::create_dir_all(&checkout).unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let tid = ThreadId::new("th-disk");
    let open = make_pr_summary(1, "feat/one", PullRequestState::Open, "PR One");
    forge.link_thread_pr(tid.clone(), checkout.clone(), open.clone());
    let merged = make_pr_summary(1, "feat/one", PullRequestState::Merged, "PR One");
    {
        let _mounted = mount(disk.path(), Access::Unknown);
        assert!(forge.update_linked_pr_summary(&tid, data.path().to_path_buf(), merged));
        let link = forge.linked_thread_prs(&tid).remove(0);
        assert_eq!(link.summary.state, PullRequestState::Merged);
        assert_eq!(link.cwd, checkout);
    }
    // A folder that is not on this host moves to the data folder, as before.
    forge.update_linked_pr_summary(&tid, data.path().to_path_buf(), open);
    assert_eq!(forge.linked_thread_prs(&tid)[0].cwd, data.path());
}
