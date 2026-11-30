use super::*;
use std::{
    collections::VecDeque,
    io,
    sync::atomic::{AtomicU64, Ordering},
};

use futures_util::{join, poll};
use tokio::sync::Semaphore;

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
        })
    }
    async fn read_detail(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestDetail, ForgeBackendError> {
        Ok(PullRequestDetail {
            summary: self.read_pull_request(request).await?,
            body: None,
            head_sha: None,
            reviewers: None,
            checks: None,
            merge_capabilities: None,
        })
    }
    async fn read_providers(
        &self,
        request: &PullRequestRef,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeBackendError> {
        self.read_pull_request(request).await?;
        Ok(vec![])
    }
}

#[tokio::test]
async fn visible_detail_refresh_deadline_tracks_cached_open_and_merged_ttl() {
    for (state, ttl) in [
        (PullRequestState::Open, 60),
        (PullRequestState::Merged, 600),
    ] {
        let (service, backend, clock) = setup();
        backend.push(Reply::success("detail", state));
        let lease = service.try_open_visible(request()).unwrap();
        let detail = service.read_detail(lease.id()).await.unwrap();
        assert_eq!(lease.refresh_after(&detail), Duration::from_secs(ttl));
        clock.advance(ttl - 1);
        assert_eq!(lease.refresh_after(&detail), Duration::from_secs(1));
        clock.advance(1);
        assert_eq!(lease.refresh_after(&detail), Duration::ZERO);
    }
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

#[test]
fn visible_surfaces_are_bounded_shared_and_released_on_drop() {
    let (service, backend, _) = setup();
    let another_handle = service.clone();
    let mut leases: Vec<_> = (0..MAX_VISIBLE_SURFACES)
        .map(|_| service.try_open_visible(request()).unwrap())
        .collect();
    assert!(matches!(
        another_handle.try_open_visible(request()),
        Err(ForgeError::Busy)
    ));
    assert_eq!(
        service.state.lock().unwrap().surfaces.len(),
        MAX_VISIBLE_SURFACES
    );
    drop(leases.pop());
    let replacement = another_handle.try_open_visible(request()).unwrap();
    assert_eq!(
        service.state.lock().unwrap().surfaces.len(),
        MAX_VISIBLE_SURFACES
    );
    drop(replacement);
    drop(leases);
    assert!(service.state.lock().unwrap().surfaces.is_empty());
    assert!(backend.calls().is_empty());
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
        "reviewDecision": "future-review", "checksState": "future-check", "mergeability": "future-merge", "rebaseRequired": false
    });
    assert!(helper::validate_summary(valid.clone(), &key).is_ok());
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
    ] {
        let mut v = valid.clone();
        v[optional] = Value::Null;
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
            helper::validate_summary(invalid, &key),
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
    ] {
        optional_absent.as_object_mut().unwrap().remove(field);
    }
    assert!(helper::validate_summary(optional_absent, &key).is_ok());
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
            };
            Ok(ForgeRead::Detail(PullRequestDetail {
                summary,
                body: Some("body".into()),
                head_sha: None,
                reviewers: None,
                checks: None,
                merge_capabilities: None,
            }))
        }
        .boxed())
    }
}

#[tokio::test]
async fn detail_cache_obeys_open_and_merged_ttl_with_account_scopes() {
    for (merged, ttl) in [(false, 60), (true, 600)] {
        let scratch =
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/goat2/scratch/forge");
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

#[tokio::test]
async fn visible_surface_churn_leaves_no_surfaces_or_signals() {
    let (service, _backend, _) = setup();
    for _ in 0..200 {
        let lease = service.try_open_visible(request()).unwrap();
        let changes = lease.changes();
        service.invalidate(&request());
        drop(lease);
        drop(changes);
    }
    assert_eq!(service.visible_surface_count(), 0);
    let state = service.state.lock().unwrap();
    assert!(state.surfaces.is_empty());
    assert!(state.flights.is_empty());
}
