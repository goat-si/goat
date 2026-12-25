//! End-to-end integration tests for P3-G Slice 1: `crate::forge` wired into `goat2-host`
//! (`core`, `commands`, `ws`) + local Git commit/push/create-PR & PR status/check polling.
//!
//! Zero network calls, deterministic synchronization (no fixed sleeps), real temporary Git
//! repositories with local bare remotes, and real local WebSocket server.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, ModelSelection, PullRequestChecksState, PullRequestState, PullRequestSummary,
    ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::forge::credentials::{
    CredentialIdentity, CredentialMaterial, CredentialMetadata, CredentialStore,
};
use goat2_host::forge::git_actions::PublishRepositoryLookup;
use goat2_host::forge::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
#[cfg(unix)]
use goat2_host::forge::host::GhCliPrDriver;
use goat2_host::forge::host::{ForgeHostConfig, ForgePollCadence};
use goat2_host::forge::protocol::{
    ForgeProviderStatus as ProtoProviderStatus, ProviderAuth as ProtoProviderAuth,
    PullRequestCheck as ProtoCheck, PullRequestDetail as ProtoDetail,
};
use goat2_host::forge::{
    DispatchFence, ExecutionContext, ForgeBackend, ForgeBackendError, ForgeOperation, ForgeRead,
    ForgeService, PrReadParams, PullRequestRef, ScopedForgeBackend,
};
use goat2_host::secrets::SecretValue;
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

// The isolated trace child enables Git tracing before the test harness starts any threads.
extern "C" fn r2_trace_before_main() {
    if let Some(path) = std::env::var_os("GOAT_R2_PUBLISH_TRACE") {
        goat2_host_testkit::isolate_git_config();
        // SAFETY: this initializer runs before the test harness starts threads, and the child
        // contains only synthetic Git repositories and a fake forge driver.
        unsafe { std::env::set_var("GIT_TRACE2_EVENT", path) };
    }
}
#[used]
#[cfg_attr(
    target_vendor = "apple",
    unsafe(link_section = "__DATA,__mod_init_func")
)]
#[cfg_attr(
    any(target_os = "linux", target_os = "android", target_os = "freebsd"),
    unsafe(link_section = ".init_array")
)]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
static R2_TRACE_BEFORE_MAIN: extern "C" fn() = r2_trace_before_main;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[tokio::test]
async fn cwd_only_git_writes_require_explicit_intent() {
    let (_repo, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let _thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy();
    for (kind, extra) in [
        ("git_pull", json!({})),
        ("git_run_action", json!({"action": "commit"})),
        ("git_create_branch", json!({"branch": "should-not-exist"})),
        ("git_checkout_branch", json!({"branch": "main"})),
        ("git_delete_branch", json!({"branch": "should-not-exist"})),
    ] {
        let mut frame = json!({"type": kind, "reqId": kind, "clientRequestId": kind, "cwd": cwd});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        send_json(&mut ws, frame).await;
        let response = recv_until(&mut ws, |v| v["reqId"] == kind).await;
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["error"]["reason"], "not_allowed", "{response}");
    }
    send_json(&mut ws, json!({"type": "git_create_branch", "reqId": "local", "clientRequestId": "local", "cwd": cwd, "branch": "local-draft", "cwdOnlyIntent": "local_draft"})).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "local").await;
    assert_eq!(response["ok"], true, "{response}");
    server.abort();
}

#[derive(Default)]
struct MockForgeBackend {
    checkout_calls: AtomicUsize,
    summary_calls: AtomicUsize,
    detail_calls: AtomicUsize,
    provider_calls: AtomicUsize,
    parent_host_swap_marker: Mutex<Option<PathBuf>>,
    detail: Mutex<Option<ProtoDetail>>,
    providers: Mutex<Vec<ProtoProviderStatus>>,
}

impl MockForgeBackend {
    fn with_detail(detail: ProtoDetail) -> Arc<Self> {
        Arc::new(Self {
            checkout_calls: AtomicUsize::new(0),
            summary_calls: AtomicUsize::new(0),
            detail_calls: AtomicUsize::new(0),
            provider_calls: AtomicUsize::new(0),
            parent_host_swap_marker: Mutex::new(None),
            detail: Mutex::new(Some(detail)),
            providers: Mutex::new(vec![ProtoProviderStatus {
                kind: "github".into(),
                label: "GitHub".into(),
                executable: Some("gh".into()),
                status: "available".into(),
                version: Some("2.65.0".into()),
                install_hint: "Install gh".into(),
                detail: None,
                token_diagnostics: Some(goat2_contracts::ForgeTokenDiagnostics {
                    kind: "classic".into(),
                    missing_scopes: Some(vec!["workflow".into()]),
                }),
                auth: ProtoProviderAuth {
                    status: "authenticated".into(),
                    account: Some("octocat".into()),
                    host: Some("github.com".into()),
                    detail: None,
                    accounts: None,
                },
            }]),
        })
    }

    fn set_detail(&self, detail: ProtoDetail) {
        *self.detail.lock().unwrap() = Some(detail);
    }
}

#[async_trait]
impl ForgeBackend for MockForgeBackend {
    async fn read_repository_parent(
        &self,
        request: &goat2_host::forge::RepositoryRef,
    ) -> Result<goat2_host::forge::RepositoryParent, ForgeBackendError> {
        assert_eq!(request.host, "github.com");
        assert_eq!(request.repository, "fork/project");
        if let Some(marker) = self.parent_host_swap_marker.lock().unwrap().take() {
            std::fs::write(marker, b"swapped").unwrap();
        }
        Ok(goat2_host::forge::RepositoryParent {
            repository: request.repository.clone(),
            parent: Some("upstream/project".into()),
        })
    }
    async fn read_pr(
        &self,
        request: &PullRequestRef,
        params: &PrReadParams,
    ) -> Result<ForgeRead, ForgeBackendError> {
        if request.number.get() == 404 && matches!(params, PrReadParams::CheckoutInfo) {
            return Err(Box::new(goat2_host::forge::ForgeError::NotFound));
        }
        if matches!(params, PrReadParams::CheckoutInfo) {
            self.checkout_calls.fetch_add(1, Ordering::SeqCst);
        }
        Ok(match params {
            PrReadParams::Issue => ForgeRead::Issue(Box::new(serde_json::from_value(json!({"host":"github.com","repository":"owner/repo","number":42,"url":"https://github.com/owner/repo/issues/42","title":"Fixture issue","state":"open","stateReason":null,"author":null,"labels":[],"assignees":[],"body":"Body","commentCount":0})).unwrap())),
            PrReadParams::IssueComments { page } => ForgeRead::IssueComments(Box::new(serde_json::from_value(json!({"items":[{"id":1,"url":"https://github.com/owner/repo/issues/42#issuecomment-1","body":"Fixture comment","createdAt":"2026-12-01T00:00:00Z","author":null}],"hasOlder":true,"page":if *page == 0 { 2 } else { *page }})).unwrap())),
            PrReadParams::IssueSearch { input } => { if input.created_since.is_some() { assert_eq!(input.expected_account_id.as_deref(), Some("viewer-1")); } else { assert_eq!(input.query, "cache"); assert_eq!(input.labels, ["bug"]); assert!(input.assigned_to_me); } let state = if input.created_since.is_some() { "closed" } else { "open" }; let mut response = json!({"items":[{"host":"github.com","repository":"owner/repo","number":42,"url":"https://github.com/owner/repo/issues/42","title":"Fixture issue","state":state,"stateReason":null,"author":null,"labels":[],"assignees":[],"commentCount":0,"updatedAt":"2026-12-01T00:00:00Z"}],"hasMore":input.page == 34,"incomplete":false}); if input.page == 34 { response["nextPage"] = 35.into(); } ForgeRead::IssueSearch(Box::new(serde_json::from_value(response).unwrap())) },
            PrReadParams::CheckoutInfo => ForgeRead::CheckoutInfo(goat2_host::forge::checkout_info::CheckoutInfo { number: request.number, title: "Test PR".into(), url: format!("https://github.com/{}/pull/{}", request.repository, request.number), base_branch: "main".into(), head_branch: "feature".into(), head_sha: None, head_repository_name_with_owner: None, is_cross_repository: false, head_ref: format!("refs/pull/{}/head", request.number), head_repository_clone_url: None }),
            PrReadParams::CheckLog { .. } => ForgeRead::CheckLog(goat2_contracts::PullRequestCheckLog { log: Some("fixture log".into()), detail: None }),
            PrReadParams::WorkflowRuns { include_workflows, .. } => ForgeRead::WorkflowRuns(goat2_contracts::PullRequestWorkflowRuns { runs: vec![], jobs: vec![], truncated: false, workflows: include_workflows.then(|| vec![serde_json::from_value(json!({"id":9,"name":"Deploy","inputs":[{"name":"target","description":"Target","type":"choice","required":true,"options":["prod"]}]})).unwrap()]), artifacts: None, artifact: None }),
            PrReadParams::BuildArtifacts { .. } => ForgeRead::WorkflowRuns(goat2_contracts::PullRequestWorkflowRuns { runs: vec![], jobs: vec![], truncated: false, workflows: None, artifacts: Some(vec![]), artifact: None }),
            PrReadParams::Deployments => ForgeRead::Deployments(Box::new(goat2_contracts::PullRequestDeployments { head_sha: "a".repeat(40), deployments: vec![], pending_reviews: vec![], truncated: false })),
            PrReadParams::Timeline => ForgeRead::Timeline(serde_json::from_value(json!({"comments":[],"commentCount":0,"commentsTruncated":false,"reviewThreads":[{"id":"thread","path":"a","line":2,"side":"right","isResolved":false,"isOutdated":true,"comments":[{"id":"comment","author":null,"body":"suggestion","createdAt":"2026-01-01T00:00:00Z","url":null,"diffHunk":"@@ -1 +1 @@\n-old\n+new\n","originalStartLine":2,"originalLine":2}]}],"commits":[]})).unwrap()),
            PrReadParams::ViewedFiles => ForgeRead::ViewedFiles(serde_json::from_value(json!({"files":[{"path":"a","state":"dismissed"}],"truncated":true})).unwrap()),
            PrReadParams::Diff { .. } => ForgeRead::Diff(goat2_contracts::PullRequestDiffResult { patch: "test patch".into(), truncated: false, next_cursor: None, omitted_file_stats: None, revision: None, withheld_files_readable: None, merge_proof: None, patches_deferred: None, files: None, patches_cursor: None }),
            PrReadParams::DiffBatch { .. } => return Err(Box::new(goat2_host::forge::ForgeError::Unavailable)),
            PrReadParams::Contents { .. } => ForgeRead::DiffFileContents(goat2_contracts::PullRequestDiffFileContentsResult { old_contents: "old".into(), new_contents: "new".into() }),
        })
    }
    async fn read_pull_request(
        &self,
        _request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        self.summary_calls.fetch_add(1, Ordering::SeqCst);
        let detail = self
            .detail
            .lock()
            .unwrap()
            .clone()
            .expect("mock detail configured");
        Ok(detail.summary)
    }

    async fn read_detail(
        &self,
        _request: &PullRequestRef,
    ) -> Result<ProtoDetail, ForgeBackendError> {
        self.detail_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .detail
            .lock()
            .unwrap()
            .clone()
            .expect("mock detail configured"))
    }

    async fn read_providers(
        &self,
        _request: &PullRequestRef,
    ) -> Result<Vec<ProtoProviderStatus>, ForgeBackendError> {
        self.provider_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.providers.lock().unwrap().clone())
    }
}

#[tokio::test]
async fn pr_checkout_is_idempotent_and_confines_cwd() {
    let scratch = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pr_host_methods");
    std::fs::create_dir_all(&scratch).unwrap();
    // Other lanes run this suite concurrently, so never reuse their checkout directory.
    let checkout_dir = tempfile::Builder::new()
        .prefix("checkout-host-")
        .tempdir_in(scratch)
        .unwrap();
    let root = checkout_dir.path();
    let bare = root.join("origin.git");
    let work = root.join("work");
    let data = root.join("data");
    let outside = root.join("outside");
    for p in [&bare, &work, &data, &outside] {
        std::fs::create_dir_all(p).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["init", "--initial-branch=main"]);
    std::fs::write(work.join("file"), "initial").unwrap();
    run_git(&work, &["add", "file"]);
    run_git(&work, &["commit", "-m", "initial"]);
    run_git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run_git(&work, &["checkout", "-b", "feature"]);
    run_git(
        &work,
        &[
            "push",
            "origin",
            "HEAD:refs/pull/42/head",
            "HEAD:refs/heads/feature",
        ],
    );
    run_git(&work, &["checkout", "main"]);
    run_git(&work, &["branch", "-D", "feature"]);
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    run_git(
        &work,
        &[
            "config",
            &format!("url.file://{}.insteadOf", bare.display()),
            "https://github.com/owner/repo.git",
        ],
    );
    let mut detail = sample_detail(PullRequestChecksState::Passing, "success");
    detail.summary.head_branch = "feature".into();
    let backend = MockForgeBackend::with_detail(detail);
    let (host, mut ws, server) = start_ws_host(&data, backend.clone(), MockPrDriver::new()).await;
    let tid = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_prepare_pull_request_thread", "reqId":"missing", "clientRequestId":"missing", "cwd":work, "threadId":tid, "reference":{"host":"github.com", "repository":"owner/repo", "number":404}, "mode":"local"})).await;
    let missing = recv_until(&mut ws, |v| v["reqId"] == "missing").await;
    assert_eq!(missing["error"]["reason"], "not_found", "{missing}");
    let mut frame = json!({"type":"git_prepare_pull_request_thread", "reqId":"one", "clientRequestId":"checkout-once", "cwd":work, "threadId":tid, "reference":"#42", "mode":"local"});
    let original = frame.clone();
    send_json(&mut ws, frame.clone()).await;
    let first = recv_until(&mut ws, |v| v["reqId"] == "one").await;
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(
        first["value"]["gitPreparePullRequestThread"]["branch"],
        "feature"
    );
    frame["reqId"] = "two".into();
    send_json(&mut ws, frame.clone()).await;
    let second = recv_until(&mut ws, |v| v["reqId"] == "two").await;
    assert_eq!(
        second["value"]["gitPreparePullRequestThread"],
        first["value"]["gitPreparePullRequestThread"]
    );
    assert_eq!(second["value"]["deduped"], true);
    assert_eq!(backend.checkout_calls.load(Ordering::SeqCst), 1);
    run_git(&work, &["checkout", "main"]);
    let mut create = json!({"type":"git_prepare_pull_request_thread", "reqId":"worktree-one", "clientRequestId":"worktree-one", "cwd":work, "threadId":tid, "reference":"#42", "mode":"worktree"});
    send_json(&mut ws, create.clone()).await;
    let created = recv_until(&mut ws, |v| v["reqId"] == "worktree-one").await;
    assert_eq!(created["ok"], true, "{created}");
    let target = PathBuf::from(
        created["value"]["gitPreparePullRequestThread"]["worktreePath"]
            .as_str()
            .unwrap(),
    );
    let other_tid = start_thread_keyed(&host, "start-other-pr-thread", &target).await;
    let mut linked = sample_detail(PullRequestChecksState::Passing, "success").summary;
    linked.head_branch = "feature".into();
    host.forge()
        .link_thread_pr(tid.as_str().into(), work.clone(), linked.clone());
    host.forge()
        .link_thread_pr(other_tid.as_str().into(), target.clone(), linked);
    let before = run_git(&target, &["rev-parse", "HEAD"]);
    create["reqId"] = "worktree-two".into();
    create["clientRequestId"] = "worktree-two".into();
    send_json(&mut ws, create).await;
    let refused = recv_until(&mut ws, |v| v["reqId"] == "worktree-two").await;
    assert_eq!(
        refused["error"]["reason"], "failed_precondition",
        "{refused}"
    );
    assert_eq!(run_git(&target, &["rev-parse", "HEAD"]), before);
    let calls_after_worktrees = backend.checkout_calls.load(Ordering::SeqCst);
    frame["reqId"] = "outside".into();
    frame["clientRequestId"] = "outside".into();
    frame["cwd"] = json!(outside);
    send_json(&mut ws, frame.clone()).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "outside").await;
    assert_eq!(denied["ok"], false, "{denied}");
    frame["reqId"] = "outside-again".into();
    send_json(&mut ws, frame).await;
    let denied_again = recv_until(&mut ws, |v| v["reqId"] == "outside-again").await;
    assert_eq!(denied_again["error"], denied["error"]);
    assert_eq!(
        backend.checkout_calls.load(Ordering::SeqCst),
        calls_after_worktrees
    );
    ws.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while ws.next().await.is_some() {}
    })
    .await
    .unwrap();
    host.shutdown().await;
    server.abort();
    let _ = server.await;
    drop(ws);
    drop(host);
    let mut crash = original.clone();
    crash["reqId"] = "crash-replay".into();
    crash["clientRequestId"] = "checkout-crash".into();
    let mut crash_args = crash.clone();
    crash_args.as_object_mut().unwrap().remove("reqId");
    let keys = goat2_host_ports::mcp::keys::KeysHandle(goat2_host_ports::mcp::keys::Keys::Durable(
        Arc::new(
            goat2_host_ports::mcp::keys::KeyStore::open(
                &data,
                goat2_host_ports::mcp::keys::now_ms(),
            )
            .unwrap(),
        ),
    ));
    assert!(matches!(
        goat2_host_ports::core::command_receipts::reserve_checkout(
            &keys,
            "checkout-crash",
            &crash_args
        )
        .await
        .unwrap(),
        goat2_host_ports::core::command_receipts::CheckoutReservation::Fresh
    ));
    std::fs::write(work.join("README.md"), "simulated crash mutation\n").unwrap();
    run_git(&work, &["add", "README.md"]);
    run_git(&work, &["commit", "-m", "simulated mutation"]);
    let crash_head = run_git(&work, &["rev-parse", "HEAD"]);
    drop(keys);
    let (restarted, mut ws, server) =
        start_ws_host(&data, backend.clone(), MockPrDriver::new()).await;
    send_json(&mut ws, crash.clone()).await;
    let unknown = recv_until(&mut ws, |v| v["reqId"] == "crash-replay").await;
    assert_eq!(unknown["error"]["reason"], "unknown_outcome", "{unknown}");
    assert_eq!(unknown["error"]["retryable"], false);
    crash["reqId"] = "crash-replay-again".into();
    send_json(&mut ws, crash).await;
    let unknown_again = recv_until(&mut ws, |v| v["reqId"] == "crash-replay-again").await;
    assert_eq!(unknown_again["error"], unknown["error"]);
    assert_eq!(run_git(&work, &["rev-parse", "HEAD"]), crash_head);
    assert_eq!(
        backend.checkout_calls.load(Ordering::SeqCst),
        calls_after_worktrees
    );
    let mut replay = original;
    replay["reqId"] = "after-restart".into();
    send_json(&mut ws, replay.clone()).await;
    let after = recv_until(&mut ws, |v| v["reqId"] == "after-restart").await;
    assert_eq!(after["ok"], true, "{after}");
    assert_eq!(
        after["value"]["gitPreparePullRequestThread"],
        first["value"]["gitPreparePullRequestThread"]
    );
    assert_eq!(
        backend.checkout_calls.load(Ordering::SeqCst),
        calls_after_worktrees
    );
    replay["reqId"] = "conflict-after-restart".into();
    replay["reference"] = "#43".into();
    send_json(&mut ws, replay).await;
    let conflict = recv_until(&mut ws, |v| v["reqId"] == "conflict-after-restart").await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    restarted.shutdown().await;
    server.abort();
}

#[derive(Default)]
struct MockPrDriver {
    existing: Mutex<Option<PullRequestSummary>>,
    created_calls: AtomicUsize,
    find_calls: AtomicUsize,
    swap_on_find_marker: Mutex<Option<PathBuf>>,
    ready_calls: AtomicUsize,
    ready_error: Mutex<Option<GitActionError>>,
    create_error: Mutex<Option<GitActionError>>,
    last_create: Mutex<Option<CreatePrInput>>,
    publish_calls: AtomicUsize,
    last_publish: Mutex<Option<(String, goat2_contracts::PublishVisibility)>>,
    publish_url_override: Mutex<Option<String>>,
    lock_config_after_create: AtomicBool,
    add_remote_during_ready: AtomicBool,
    add_remote_during_create: AtomicBool,
    publish_gate: Mutex<Option<(Arc<tokio::sync::Semaphore>, Arc<tokio::sync::Semaphore>)>>,
    publish_unknown: AtomicBool,
    lookup_found: AtomicBool,
    lookup_public: AtomicBool,
    lookup_absent: AtomicBool,
    lookup_calls: AtomicUsize,
    publish_account_calls: AtomicUsize,
    switch_account_on_second_check: AtomicBool,
}

impl MockPrDriver {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

#[async_trait]
impl ForgePrDriver for MockPrDriver {
    async fn lookup_published_repository(
        &self,
        _cwd: &Path,
        repository: &str,
    ) -> Result<PublishRepositoryLookup, GitActionError> {
        self.lookup_calls.fetch_add(1, Ordering::SeqCst);
        if self.lookup_absent.load(Ordering::SeqCst) {
            return Ok(PublishRepositoryLookup::ConfirmedAbsent);
        }
        if !self.lookup_found.load(Ordering::SeqCst) {
            return Err(GitActionError::Unavailable("not confirmed".into()));
        }
        Ok(PublishRepositoryLookup::Existing {
            full_name: Some(repository.into()),
            owner: Some(repository.split('/').next().unwrap_or_default().into()),
            visibility: Some(
                if self.lookup_public.load(Ordering::SeqCst) {
                    "public"
                } else {
                    "private"
                }
                .into(),
            ),
            archived: Some(false),
        })
    }
    async fn publish_account(&self, _cwd: &Path) -> Result<String, GitActionError> {
        let call = self.publish_account_calls.fetch_add(1, Ordering::SeqCst);
        if call > 0 && self.switch_account_on_second_check.load(Ordering::SeqCst) {
            return Ok("other-user".into());
        }
        Ok("owner".into())
    }
    async fn create_repository(
        &self,
        cwd: &Path,
        repository: &str,
        visibility: goat2_contracts::PublishVisibility,
    ) -> Result<goat2_contracts::PublishedRepository, GitActionError> {
        self.publish_calls.fetch_add(1, Ordering::SeqCst);
        *self.last_publish.lock().unwrap() = Some((repository.to_owned(), visibility));
        let gate = self.publish_gate.lock().unwrap().take();
        if let Some((started, release)) = gate {
            started.add_permits(1);
            release.acquire().await.unwrap().forget();
        }
        if self.lock_config_after_create.swap(false, Ordering::SeqCst) {
            std::fs::write(cwd.join(".git/config.lock"), "test lock").unwrap();
        }
        if self.publish_unknown.swap(false, Ordering::SeqCst) {
            return Err(GitActionError::ForgeFailed("outcome unknown".into()));
        }
        if self.add_remote_during_create.swap(false, Ordering::SeqCst) {
            run_git(
                cwd,
                &["remote", "add", "other", "https://example.test/existing"],
            );
        }
        Ok(goat2_contracts::PublishedRepository {
            provider: "github".into(),
            name_with_owner: repository.into(),
            url: self
                .publish_url_override
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| format!("https://github.com/{repository}")),
            ssh_url: format!("git@github.com:{repository}.git"),
        })
    }
    async fn check_ready(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.ready_calls.fetch_add(1, Ordering::SeqCst);
        if self.add_remote_during_ready.swap(false, Ordering::SeqCst) {
            run_git(
                cwd,
                &["remote", "add", "origin", "https://example.test/existing"],
            );
        }
        if let Some(err) = self.ready_error.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(())
    }

    async fn find_open_pr(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        self.find_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(marker) = self.swap_on_find_marker.lock().unwrap().take() {
            std::fs::write(marker, b"swapped").unwrap();
        }
        Ok(self
            .existing
            .lock()
            .unwrap()
            .clone()
            .filter(|pr| pr.head_branch == head_branch))
    }

    async fn create_pr(
        &self,
        _cwd: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        self.created_calls.fetch_add(1, Ordering::SeqCst);
        *self.last_create.lock().unwrap() = Some(input.clone());
        if let Some(err) = self.create_error.lock().unwrap().clone() {
            return Err(err);
        }
        let target = input
            .expected_base_repository
            .as_deref()
            .unwrap_or("github.com/owner/repo");
        let (host, repository) = target.split_once('/').unwrap();
        let summary = PullRequestSummary {
            host: host.into(),
            repository: repository.into(),
            number: NonZeroU32::new(42).unwrap(),
            url: format!("https://{target}/pull/42"),
            state: PullRequestState::Open,
            title: input.title,
            head_branch: input.head_branch,
            base_branch: input.base_branch,
            is_draft: input.draft,
            updated_at: Some("2026-12-01T08:00:00Z".into()),
            synced_at: "2026-12-01T08:00:00Z".into(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: Some(PullRequestChecksState::Pending),
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        };
        *self.existing.lock().unwrap() = Some(summary.clone());
        Ok(summary)
    }
}

fn sample_detail(checks_state: PullRequestChecksState, check_status: &str) -> ProtoDetail {
    ProtoDetail {
        merge_queue: None,
        merge_queue_removal: None,
        closing_issues: None,
        maintainer_can_modify: None,
        can_edit_maintainer_edits: None,
        summary: PullRequestSummary {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: NonZeroU32::new(42).unwrap(),
            url: "https://github.com/owner/repo/pull/42".into(),
            state: PullRequestState::Open,
            title: "Wire forge host".into(),
            head_branch: "feat/s12".into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: Some("2026-12-01T08:00:00Z".into()),
            synced_at: "2026-12-01T08:00:00Z".into(),
            author: None,
            additions: Some(12),
            deletions: Some(2),
            changed_files: Some(1),
            review_decision: None,
            checks_state: Some(checks_state),
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        },
        body: Some("PR description".into()),
        head_sha: Some("deadbeef".into()),
        reviewers: None,
        checks: Some(vec![ProtoCheck {
            name: "ci/rust".into(),
            status: check_status.into(),
            description: Some("tests".into()),
            url: Some("https://github.com/owner/repo/runs/1".into()),
            required: Some(true),
            placeholder: None,
        }]),
        merge_state_status: None,
        behind_by: None,
        merge_capabilities: None,
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .env("HOME", cwd)
        .env("XDG_CONFIG_HOME", cwd.join(".config"))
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

/// Create a bare `origin` remote and a cloned working repository on `main`, with `origin/HEAD`
/// pointing to `origin/main`.
fn init_repo_with_origin() -> (TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let bare = root.path().join("origin.git");
    let work = root.path().join("work");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["init", "--initial-branch=main"]);
    run_git(&work, &["config", "user.name", "GOAT Test"]);
    run_git(&work, &["config", "user.email", "test@goat.local"]);
    run_git(&work, &["config", "commit.gpgsign", "false"]);
    run_git(&work, &["config", "push.default", "simple"]);
    run_git(&work, &["config", "tag.gpgsign", "false"]);
    std::fs::write(work.join("README.md"), "# initial\n").unwrap();
    run_git(&work, &["add", "README.md"]);
    run_git(&work, &["commit", "-m", "initial commit"]);
    run_git(
        &work,
        &["remote", "add", "origin", bare.to_str().expect("utf8")],
    );
    run_git(&work, &["push", "-u", "origin", "main"]);
    run_git(&work, &["remote", "set-head", "origin", "main"]);
    (root, bare, work)
}

#[cfg(unix)]
#[tokio::test]
async fn gh_create_uses_primary_base_repository_in_fork_layout() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &["remote", "set-url", "origin", "gh:base-owner/project.git"],
    );
    run_git(
        &work,
        &["config", "url.https://github.com/.insteadOf", "gh:"],
    );
    run_git(
        &work,
        &[
            "remote",
            "add",
            "fork",
            "https://github.com/base-owner/project.git",
        ],
    );
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "fork",
            "https://github.com/contributor/project.git",
        ],
    );
    run_git(&work, &["config", "branch.main.remote", "fork"]);
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("gh");
    write_test_script(
        &script,
        r#"#!/bin/sh
HOME="$(dirname "$0")"; export HOME
case "$1 $2" in
  "pr create")
    found=no
    head=no
    while [ "$#" -gt 0 ]; do
      if [ "$1" = "--repo" ] && [ "${2:-}" = "github.com/base-owner/project" ]; then found=yes; fi
      if [ "$1" = "--head" ] && [ "${2:-}" = "contributor:topic" ]; then head=yes; fi
      shift
    done
    [ "$found" = yes ] || { echo 'missing base repository' >&2; exit 1; }
    [ "$head" = yes ] || { echo 'missing fork head' >&2; exit 1; }
    echo 'https://github.com/base-owner/project/pull/77';;
  "pr list")
    found=no
    while [ "$#" -gt 0 ]; do
      if [ "$1" = "--repo" ] && [ "${2:-}" = "github.com/base-owner/project" ]; then found=yes; fi
      shift
    done
    [ "$found" = yes ] || { echo 'missing base repository' >&2; exit 1; }
    echo '[{"number":1,"title":"Wrong fork","url":"https://github.com/base-owner/project/pull/1","state":"OPEN","isDraft":false,"headRefName":"topic","baseRefName":"main","headRepositoryOwner":{"login":"other"},"headRepository":{"name":"project"}},{"number":2,"title":"Wrong base","url":"https://github.com/base-owner/project/pull/2","state":"OPEN","isDraft":false,"headRefName":"topic","baseRefName":"develop","headRepositoryOwner":{"login":"contributor"},"headRepository":{"name":"project"}},{"number":77,"title":"Correct fork","url":"https://github.com/base-owner/project/pull/77","state":"OPEN","isDraft":false,"headRefName":"topic","baseRefName":"main","headRepositoryOwner":{"login":"contributor"},"headRepository":{"name":"project"}}]';;
  *) exit 1;;
esac
"#,
    );
    let driver = GhCliPrDriver::new(&script);
    let found = driver
        .find_open_pr_for_base(&work, "topic", "main", "origin", "fork")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.number.get(), 77);
    let result = driver
        .create_pr(
            &work,
            CreatePrInput {
                head_branch: "topic".into(),
                head_remote: "fork".into(),
                base_branch: "main".into(),
                base_remote: "origin".into(),
                expected_head_sha: None,
                expected_base_repository: None,
                expected_head_repository: None,
                title: "Title".into(),
                body: "Body".into(),
                draft: false,
            },
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    // A remote changed after admission must be refused before the create command is sent.
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/other-owner/project.git",
        ],
    );
    let changed = driver
        .create_pr(
            &work,
            CreatePrInput {
                head_branch: "topic".into(),
                head_remote: "fork".into(),
                base_branch: "main".into(),
                base_remote: "origin".into(),
                expected_head_sha: None,
                expected_base_repository: Some("github.com/base-owner/project".into()),
                expected_head_repository: Some("github.com/contributor/project".into()),
                title: "Title".into(),
                body: "Body".into(),
                draft: false,
            },
        )
        .await;
    assert!(matches!(changed, Err(GitActionError::Precondition(_))));
    run_git(
        &work,
        &["remote", "set-url", "origin", "gh:base-owner/project.git"],
    );
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "fork",
            "https://github.com/contributor/other.git",
        ],
    );
    assert!(
        driver
            .find_open_pr_for_base(&work, "topic", "main", "origin", "fork")
            .await
            .unwrap()
            .is_none()
    );
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "--add",
            "--push",
            "fork",
            "https://github.com/contributor/project.git",
        ],
    );
    assert!(
        driver
            .find_open_pr_for_base(&work, "topic", "main", "origin", "fork")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn git_status_reads_pr_templates_only_on_request() {
    let (_repo, _bare, work) = init_repo_with_origin();
    std::fs::create_dir_all(work.join(".github/PULL_REQUEST_TEMPLATE")).unwrap();
    std::fs::write(work.join(".github/PULL_REQUEST_TEMPLATE/bug.md"), "## Bug").unwrap();
    run_git(&work, &["add", ".github"]);
    run_git(&work, &["commit", "-m", "add template"]);
    run_git(&work, &["push"]);
    run_git(&work, &["checkout", "-b", "feature/templates"]);
    run_git(&work, &["push", "-u", "origin", "feature/templates"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy();
    send_json(
        &mut ws,
        json!({"type":"subscribe_host_status", "subId":"templates-capability"}),
    )
    .await;
    let capabilities = recv_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "templates-capability"
    })
    .await;
    assert!(
        capabilities["pullRequestMethods"]
            .as_array()
            .is_some_and(|methods| methods
                .iter()
                .any(|method| method == "git_create_pr_templates")),
        "{capabilities}"
    );
    send_json(&mut ws, json!({"type":"git_status", "reqId":"plain", "clientRequestId":"plain", "cwd":cwd, "threadId":thread})).await;
    let plain = recv_until(&mut ws, |v| v["reqId"] == "plain").await;
    assert!(plain["value"]["gitStatus"].get("prTemplates").is_none());
    send_json(&mut ws, json!({"type":"git_status", "reqId":"templates", "clientRequestId":"templates", "cwd":cwd, "threadId":thread, "prTemplatesBase":"main"})).await;
    let templates = recv_until(&mut ws, |v| v["reqId"] == "templates").await;
    assert_eq!(
        templates["value"]["gitStatus"]["prTemplates"],
        json!([[".github/PULL_REQUEST_TEMPLATE/bug.md", "## Bug"]]),
        "{templates}"
    );
    send_json(&mut ws, json!({"type":"git_run_action", "reqId":"create-template", "clientRequestId":"create-template", "cwd":cwd, "threadId":thread, "action":"create_pr", "prTitle":"Template PR", "prBaseBranch":"main", "prTemplatePath":".github/PULL_REQUEST_TEMPLATE/bug.md"})).await;
    let created = recv_until(&mut ws, |v| {
        v["reqId"] == "create-template" && v["type"] == "command_result"
    })
    .await;
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(
        driver.last_create.lock().unwrap().as_ref().unwrap().body,
        "## Bug"
    );
    server.abort();
}

#[tokio::test]
async fn git_pull_over_ws_moves_head_to_upstream() {
    let (root, bare, work) = init_repo_with_origin();
    let other = root.path().join("other");
    run_git(
        root.path(),
        &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
    );
    std::fs::write(other.join("new.txt"), "upstream\n").unwrap();
    run_git(&other, &["add", "new.txt"]);
    run_git(&other, &["commit", "-m", "upstream"]);
    run_git(&other, &["push", "origin", "main"]);
    let expected = run_git(&other, &["rev-parse", "HEAD"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_pull", "reqId":"pull", "clientRequestId":"pull", "cwd":work.to_string_lossy(), "threadId":thread_id})).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "pull").await;
    assert_eq!(
        response["value"]["gitPull"]["status"], "pulled",
        "{response}"
    );
    assert_eq!(run_git(&work, &["rev-parse", "HEAD"]), expected);
    host.shutdown().await;
    server.abort();
}

async fn start_ws_host_with_config(
    data_dir: &Path,
    forge_cfg: Option<ForgeHostConfig>,
) -> (Host, Ws, tokio::task::JoinHandle<()>) {
    let (store, _) = LaneAStore::open(data_dir).unwrap();
    let mut opts = HostOptions::new(
        data_dir.to_path_buf(),
        1,
        "ui-secret".into(),
        data_dir.to_string_lossy().into_owned(),
    );
    opts.forge = forge_cfg;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let app = ws::router(Arc::new(host.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-secret"))
        .await
        .unwrap();
    (host, ws, server)
}

async fn start_ws_host(
    data_dir: &Path,
    backend: Arc<MockForgeBackend>,
    pr_driver: Arc<MockPrDriver>,
) -> (Host, Ws, tokio::task::JoinHandle<()>) {
    start_ws_host_with_config(
        data_dir,
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend)),
            pr_driver: Some(pr_driver),
            credential_source: None,
            gitea_credentials: None,
            cli_credentials: None,
            github_app: None,
            gh_program: None,
            azure_credentials: None,
            text_generator: None,
            poll: ForgePollCadence {
                open_interval: Duration::from_secs(600),
                checks_pending_interval: Duration::from_secs(600),
                merged_interval: Duration::from_secs(600),
            },
            git: Default::default(),
        }),
    )
    .await
}

async fn send_json(ws: &mut Ws, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn recv_command_result(ws: &mut Ws, req_id: &str) -> Value {
    recv_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

async fn recv_until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .unwrap_or_else(|e| panic!("ws frame before timeout: {e:?}; seen={seen:?}"))
            .expect("ws open")
            .expect("ws ok");
        if let Message::Text(text) = msg {
            let v: Value = serde_json::from_str(&text).unwrap();
            if pred(&v) {
                return v;
            }
            seen.push(v);
        }
    }
}

async fn start_thread_keyed(host: &Host, key: &str, cwd: &Path) -> String {
    let val = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: key.into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(format!("S12 thread {key}")),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(cwd.to_string_lossy().into_owned()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    val.thread_id.unwrap().as_str().to_owned()
}

async fn start_thread(host: &Host, cwd: &Path) -> String {
    start_thread_keyed(host, "start-t", cwd).await
}

#[tokio::test]
async fn local_ui_may_move_to_unknown_listed_sibling_but_not_an_unlisted_folder() {
    let (repo, _bare, work) = init_repo_with_origin();
    let sibling = repo.path().join("sibling");
    run_git(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "feature",
            sibling.to_str().unwrap(),
        ],
    );
    let subdir = work.join("subdir");
    std::fs::create_dir(&subdir).unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"unlisted", "clientRequestId":"unlisted", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":subdir, "branch":"main"}})).await;
    let invalid = recv_until(&mut ws, |v| v["reqId"] == "unlisted").await;
    assert_eq!(invalid["ok"], false, "{invalid}");
    assert_eq!(invalid["error"]["reason"], "invalid_request", "{invalid}");
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"sibling", "clientRequestId":"sibling", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"feature"}})).await;
    let moved = recv_until(&mut ws, |v| v["reqId"] == "sibling").await;
    assert_eq!(moved["ok"], true, "{moved}");
    let id = goat2_contracts::ThreadId::new(thread);
    assert_eq!(
        host.store().card(&id).unwrap().resolved_cwd(),
        sibling.canonicalize().unwrap().to_str().unwrap()
    );
    server.abort();
}

#[tokio::test]
async fn change_thread_workspace_reuses_sibling_worktree() {
    let (repo, _bare, work) = init_repo_with_origin();
    let sibling = repo.path().join("sibling");
    run_git(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "sibling-branch",
            sibling.to_str().unwrap(),
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    start_thread_keyed(&host, "known-source", &work).await;
    start_thread_keyed(&host, "known-sibling", &sibling).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({
        "mode": "local", "root": work, "worktreePath": null, "branch": "main",
        "baseRef": null, "managed": false, "preparation": null
    }))
    .unwrap();
    host.append(
        &id,
        vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"move", "clientRequestId":"move", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"sibling-branch"}})).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "move").await;
    assert_eq!(response["ok"], true, "{response}");
    let workspace = host.store().card(&id).unwrap().workspace.unwrap();
    assert_eq!(
        workspace.worktree_path.as_deref(),
        Some(sibling.canonicalize().unwrap().to_str().unwrap())
    );
    assert_eq!(workspace.branch.as_deref(), Some("sibling-branch"));
    let seq = host.store().last_seq(&id).unwrap();
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"replay", "clientRequestId":"move", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"sibling-branch"}})).await;
    let replay = recv_until(&mut ws, |v| v["reqId"] == "replay").await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(host.store().last_seq(&id).unwrap(), seq);
    let (_other_repo, _other_bare, other) = init_repo_with_origin();
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"foreign", "clientRequestId":"foreign", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":other, "branch":"main"}})).await;
    let foreign = recv_until(&mut ws, |v| v["reqId"] == "foreign").await;
    assert_eq!(foreign["ok"], false, "{foreign}");
    assert_eq!(host.store().last_seq(&id).unwrap(), seq);
    let started: goat2_contracts::RunStarted = serde_json::from_value(
        json!({"runId":"run-active", "inputIds":[], "generation":1, "engineRef":null}),
    )
    .unwrap();
    host.append(&id, vec![goat2_contracts::LogEvent::RunStarted(started)])
        .unwrap();
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"busy-move", "clientRequestId":"busy-move", "threadId":thread, "workspaceStrategy":{"type":"root", "branch":"main"}})).await;
    let busy = recv_until(&mut ws, |v| v["reqId"] == "busy-move").await;
    assert_eq!(busy["ok"], false, "{busy}");
    assert_eq!(busy["error"]["reason"], "thread_running", "{busy}");
    let finished: goat2_contracts::RunFinished =
        serde_json::from_value(json!({"runId":"run-active", "outcome":"completed"})).unwrap();
    host.append(&id, vec![goat2_contracts::LogEvent::RunFinished(finished)])
        .unwrap();
    send_json(&mut ws, json!({"type":"archive_thread", "reqId":"archive", "clientRequestId":"archive", "threadId":thread, "archived":true})).await;
    let archived = recv_until(&mut ws, |v| v["reqId"] == "archive").await;
    assert_eq!(archived["ok"], true, "{archived}");
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"archived-move", "clientRequestId":"archived-move", "threadId":thread, "workspaceStrategy":{"type":"root", "branch":"main"}})).await;
    let refused = recv_until(&mut ws, |v| v["reqId"] == "archived-move").await;
    assert_eq!(refused["ok"], false, "{refused}");
    server.abort();
    drop(ws);
    host.shutdown().await;
    drop(host);
    let _ = server.await;
    std::fs::remove_file(data.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(
        data.path()
            .join("threads")
            .join(id.as_str())
            .join("card.json"),
    )
    .unwrap();
    let (rebuilt, _) = LaneAStore::open(data.path()).unwrap();
    let workspace = rebuilt.card(&id).unwrap().workspace.unwrap();
    assert_eq!(
        workspace.worktree_path.as_deref(),
        Some(sibling.canonicalize().unwrap().to_str().unwrap())
    );
    assert_eq!(workspace.branch.as_deref(), Some("sibling-branch"));
}

#[tokio::test]
async fn concurrent_checkout_and_workspace_move_never_record_the_old_checkout_on_the_new_workspace()
{
    let (repo, _bare, work) = init_repo_with_origin();
    run_git(&work, &["branch", "other"]);
    let sibling = repo.path().join("sibling");
    run_git(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "sibling-branch",
            sibling.to_str().unwrap(),
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, _ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    start_thread_keyed(&host, "known-sibling", &sibling).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":work, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null})).unwrap();
    host.append(
        &id,
        vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    let checkout: ClientFrame = serde_json::from_value(json!({"type":"git_checkout_branch", "reqId":"checkout", "clientRequestId":"checkout", "threadId":thread, "cwd":work, "branch":"other"})).unwrap();
    let rebind: ClientFrame = serde_json::from_value(json!({"type":"change_thread_workspace", "reqId":"rebind", "clientRequestId":"rebind", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"sibling-branch"}})).unwrap();
    let (checkout, rebind) = tokio::join!(host.command(checkout), host.command(rebind));
    assert!(checkout.is_ok(), "{checkout:?}");
    let workspace = host.store().card(&id).unwrap().workspace.unwrap();
    if rebind.is_ok() {
        assert_eq!(
            workspace.worktree_path.as_deref(),
            Some(sibling.canonicalize().unwrap().to_str().unwrap())
        );
        assert_eq!(workspace.branch.as_deref(), Some("sibling-branch"));
    } else {
        assert_eq!(workspace.worktree_path, None);
        assert_eq!(workspace.branch.as_deref(), Some("other"));
    }
    server.abort();
}

#[tokio::test]
async fn workspace_move_rejects_registered_path_replaced_by_another_repository() {
    let (repo, _bare, work) = init_repo_with_origin();
    let sibling = repo.path().join("sibling");
    run_git(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "sibling-branch",
            sibling.to_str().unwrap(),
        ],
    );
    std::fs::remove_file(sibling.join(".git")).unwrap();
    run_git(&sibling, &["init", "--initial-branch=foreign"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    start_thread_keyed(&host, "known-sibling", &sibling).await;
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"replaced", "clientRequestId":"replaced", "threadId":thread, "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling}})).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "replaced").await;
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["error"]["reason"], "invalid_request", "{response}");
    server.abort();
}

#[tokio::test]
async fn checkout_updates_only_the_requested_thread_workspace_once() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(&work, &["branch", "feature"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    let other = start_thread_keyed(&host, "other", &work).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let other_id = goat2_contracts::ThreadId::new(other);
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({
        "mode": "local", "root": work, "worktreePath": null, "branch": "main",
        "baseRef": null, "managed": false, "preparation": null
    }))
    .unwrap();
    for target in [&id, &other_id] {
        host.append(
            target,
            vec![goat2_host::worktree::wiring::workspace_changed(
                workspace.clone(),
            )],
        )
        .unwrap();
    }
    let before = host.store().last_seq(&id).unwrap();
    let cwd = work.to_string_lossy();
    for (req, branch, with_thread, expected) in [
        ("switch", "feature", true, true),
        ("same", "feature", true, true),
        ("cwd-only", "main", false, true),
        ("failure", "missing-branch", true, false),
    ] {
        let mut frame = json!({"type":"git_checkout_branch", "reqId":req, "clientRequestId":req, "cwd":cwd, "branch":branch});
        if with_thread {
            frame["threadId"] = json!(thread);
        } else {
            frame["cwdOnlyIntent"] = json!("project");
        }
        send_json(&mut ws, frame).await;
        let response = recv_until(&mut ws, |v| v["reqId"] == req).await;
        assert_eq!(response["ok"], expected, "{response}");
        assert_eq!(
            host.store()
                .card(&id)
                .unwrap()
                .workspace
                .unwrap()
                .branch
                .as_deref(),
            Some("feature")
        );
        assert_eq!(
            host.store()
                .card(&other_id)
                .unwrap()
                .workspace
                .unwrap()
                .branch
                .as_deref(),
            Some("main")
        );
        let lines = host.store().read_after(&id, before).unwrap();
        assert_eq!(lines.len(), 1);
        let goat2_contracts::LogEvent::ThreadChanged(change) = &lines[0].event else {
            panic!("expected thread.changed")
        };
        assert_eq!(
            change
                .workspace
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .branch
                .as_deref(),
            Some("feature")
        );
        let all = host.store().read_after(&id, 0).unwrap();
        let goat2_contracts::LogEvent::ThreadCreated(created) = &all[0].event else {
            panic!("missing creation")
        };
        let epoch = host.store().card(&id).unwrap().epoch;
        let (mut replayed, mut fold) =
            goat2_thread_store::fold::initial(&id, created, &epoch, all[0].seq, &all[0].at);
        for line in &all[1..] {
            goat2_thread_store::fold::apply(&mut replayed, &mut fold, line);
        }
        assert_eq!(
            replayed.workspace.unwrap().branch.as_deref(),
            Some("feature")
        );
    }
    send_json(&mut ws, json!({"type":"git_create_branch", "reqId":"create-no-checkout", "clientRequestId":"create-no-checkout", "cwd":cwd, "threadId":thread, "branch":"unselected", "checkout":false})).await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "create-no-checkout").await["ok"],
        true
    );
    assert_eq!(host.store().read_after(&id, before).unwrap().len(), 1);
    send_json(&mut ws, json!({"type":"git_create_branch", "reqId":"create", "clientRequestId":"create", "cwd":cwd, "threadId":thread, "branch":"created"})).await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "create").await["ok"],
        true
    );
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .branch
            .as_deref(),
        Some("created")
    );
    assert_eq!(host.store().read_after(&id, before).unwrap().len(), 2);
    std::fs::write(work.join("change.txt"), "change\n").unwrap();
    send_json(&mut ws, json!({"type":"git_run_action", "reqId":"commit-feature", "clientRequestId":"commit-feature", "cwd":cwd, "threadId":thread, "action":"commit", "commitMessage":"feature work", "featureBranch":true, "branchName":"commit-feature"})).await;
    let result = recv_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "commit-feature"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["value"]["gitAction"]["branch"]["status"], "created");
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .branch
            .as_deref(),
        Some("commit-feature")
    );
    assert_eq!(host.store().read_after(&id, before).unwrap().len(), 3);
    server.abort();
    drop(ws);
    host.shutdown().await;
    drop(host);
    let _ = server.await;
    std::fs::remove_file(data.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(
        data.path()
            .join("threads")
            .join(id.as_str())
            .join("card.json"),
    )
    .unwrap();
    let (rebuilt, report) = LaneAStore::open(data.path()).unwrap();
    assert!(report.refolded.iter().any(|entry| entry == id.as_str()));
    assert_eq!(
        rebuilt
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .branch
            .as_deref(),
        Some("commit-feature")
    );
}

#[tokio::test]
async fn checkout_records_branch_when_thread_directory_is_removed() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(&work, &["branch", "without-sub"]);
    let sub = work.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("tracked.txt"), "tracked\n").unwrap();
    run_git(&work, &["add", "sub/tracked.txt"]);
    run_git(&work, &["commit", "-m", "add subdirectory"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &sub).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":sub, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null})).unwrap();
    host.append(
        &id,
        vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    send_json(&mut ws, json!({"type":"git_checkout_branch", "reqId":"remove-sub", "clientRequestId":"remove-sub", "cwd":sub, "threadId":thread, "branch":"without-sub"})).await;
    let result = recv_until(&mut ws, |v| v["reqId"] == "remove-sub").await;
    assert_eq!(result["ok"], true, "{result}");
    assert!(!sub.exists());
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .branch
            .as_deref(),
        Some("without-sub")
    );
    server.abort();
}

#[tokio::test]
async fn checkout_updates_thread_rooted_below_repository_root() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(&work, &["branch", "feature"]);
    let sub = work.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &sub).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":sub, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null})).unwrap();
    host.append(
        &id,
        vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    send_json(&mut ws, json!({"type":"git_checkout_branch", "reqId":"subroot", "clientRequestId":"subroot", "cwd":sub, "threadId":thread, "branch":"feature"})).await;
    let res = recv_until(&mut ws, |v| v["reqId"] == "subroot").await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .branch
            .as_deref(),
        Some("feature")
    );
    server.abort();
}

#[tokio::test]
async fn checkout_resolves_descendant_and_rejects_nested_repository_for_card() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(&work, &["branch", "feature"]);
    let sub = work.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let nested = sub.join("nested");
    std::fs::create_dir(&nested).unwrap();
    run_git(&nested, &["init", "-b", "main"]);
    run_git(
        &nested,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    run_git(&nested, &["branch", "nested-feature"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":work, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null})).unwrap();
    host.append(
        &id,
        vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    for (req, cwd, branch) in [
        ("descendant", &sub, "feature"),
        ("nested", &nested, "nested-feature"),
    ] {
        send_json(&mut ws, json!({"type":"git_checkout_branch", "reqId":req, "clientRequestId":req, "cwd":cwd, "threadId":thread, "branch":branch})).await;
        let res = recv_until(&mut ws, |v| v["reqId"] == req).await;
        assert_eq!(res["ok"], true, "{res}");
        assert_eq!(
            host.store()
                .card(&id)
                .unwrap()
                .workspace
                .unwrap()
                .branch
                .as_deref(),
            Some("feature")
        );
    }
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn failed_feature_commit_records_branch_and_preserves_error_replay() {
    use std::os::unix::fs::PermissionsExt;
    let (_repo, _bare, work) = init_repo_with_origin();
    let hook = work.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(work.join("change.txt"), "changed\n").unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread = start_thread(&host, &work).await;
    let id = goat2_contracts::ThreadId::new(thread.clone());
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":work, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null})).unwrap();
    host.append(
        &id,
        vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    let before = host.store().last_seq(&id).unwrap();
    let mut frame = json!({"type":"git_run_action", "reqId":"partial", "clientRequestId":"partial-key", "cwd":work, "threadId":thread, "action":"commit", "commitMessage":"feature", "featureBranch":true, "branchName":"failed-feature"});
    send_json(&mut ws, frame.clone()).await;
    let result = recv_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "partial"
    })
    .await;
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(
        result["error"]["details"]["completed"]["branch"]["status"], "created",
        "{result}"
    );
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .branch
            .as_deref(),
        Some("failed-feature")
    );
    assert_eq!(host.store().read_after(&id, before).unwrap().len(), 1);
    frame["reqId"] = json!("replay-partial");
    send_json(&mut ws, frame).await;
    let replay = recv_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "replay-partial"
    })
    .await;
    assert_eq!(replay["ok"], false, "{replay}");
    assert_eq!(replay["error"], result["error"]);
    assert_eq!(host.store().read_after(&id, before).unwrap().len(), 1);
    server.abort();
}

#[tokio::test]
async fn publish_rejects_corrupt_recovery_url_before_provider_call() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    let journal = json!({"version":1,"repository":"owner/example","expectedAccount":"owner","visibility":"private","remoteName":"origin","protocol":"https","remoteUrl":"https://user:CANARY_SECRET@github.com/owner/example","branch":"main","stage":"prepared"});
    std::fs::write(
        work.join(".git/goat2-publish-intent.json"),
        journal.to_string(),
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"bad-record", "clientRequestId":"bad-record", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "bad-record").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(!denied.to_string().contains("CANARY_SECRET"));
    assert_eq!(
        driver.ready_calls.load(Ordering::SeqCst),
        0,
        "invalid journal reached provider readiness"
    );
    assert_eq!(
        driver.publish_account_calls.load(Ordering::SeqCst),
        0,
        "invalid journal reached provider account lookup"
    );
    assert_eq!(
        driver.lookup_calls.load(Ordering::SeqCst),
        0,
        "invalid journal reached provider reconciliation"
    );
    assert_eq!(
        driver.publish_calls.load(Ordering::SeqCst),
        0,
        "an invalid journal must fail before creating a remote repository"
    );
    server.abort();
}

#[tokio::test]
async fn publish_preserves_fence_if_remote_appears_during_create() {
    let (root, _bare, work) = init_repo_with_origin();
    let bare = root.path().join("race-published.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["remote", "remove", "origin"]);
    let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
    run_git(&work, &["config", &key, "https://github.com/owner/race"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver
        .add_remote_during_create
        .store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let mut frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"race-create", "clientRequestId":"race-create", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/race", "visibility":"private", "remoteName":"origin", "protocol":"https"});
    send_json(&mut ws, frame.clone()).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "race-create").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(run_git(&work, &["remote"]), "other");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    run_git(&work, &["remote", "remove", "other"]);
    frame["reqId"] = json!("race-resume");
    frame["clientRequestId"] = json!("race-resume");
    send_json(&mut ws, frame).await;
    let resumed = recv_until(&mut ws, |v| v["reqId"] == "race-resume").await;
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn publish_does_not_create_when_git_remote_listing_fails() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    std::fs::write(work.join(".git/config"), "[invalid\n").unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"bad-git", "clientRequestId":"bad-git", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "bad-git").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 0);
    server.abort();
}

#[tokio::test]
async fn publish_refuses_unrelated_preexisting_remote() {
    let (_root, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"has-remote", "clientRequestId":"has-remote", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "has-remote").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 0);
    server.abort();
}

#[tokio::test]
async fn publish_unknown_absent_wrong_account_refuses_before_lookup() {
    let (_root, _old_bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    let journal = json!({"version":1,"repository":"owner/absent","expectedAccount":"owner","visibility":"private","remoteName":"origin","protocol":"https","remoteUrl":"https://github.com/owner/absent","branch":"main","stage":"creating"});
    std::fs::write(
        work.join(".git/goat2-publish-intent.json"),
        journal.to_string(),
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver.lookup_absent.store(true, Ordering::SeqCst);
    driver
        .switch_account_on_second_check
        .store(true, Ordering::SeqCst);
    driver
        .lock_config_after_create
        .store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository","expectedAccount":"owner","reqId":"wrong-account","clientRequestId":"wrong-account","cwd":work,"threadId":thread_id,"provider":"github","repository":"owner/absent","visibility":"private","remoteName":"origin","protocol":"https"})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "wrong-account").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("owner"),
        "{reply}"
    );
    assert_eq!(
        driver.lookup_calls.load(Ordering::SeqCst),
        0,
        "lookup must not run as the wrong account"
    );
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 0);
    assert!(run_git(&work, &["remote"]).is_empty());
    let fence: serde_json::Value = serde_json::from_slice(
        &std::fs::read(work.join(".git/goat2-publish-intent.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(fence["stage"], "creating");
    server.abort();
}

#[tokio::test]
async fn publish_unknown_confirmed_absent_creates_once() {
    let (root, _old_bare, work) = init_repo_with_origin();
    let bare = root.path().join("absent-published.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["remote", "remove", "origin"]);
    let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
    run_git(&work, &["config", &key, "https://github.com/owner/absent"]);
    let journal = json!({"version":1,"repository":"owner/absent","expectedAccount":"owner","visibility":"private","remoteName":"origin","protocol":"https","remoteUrl":"https://github.com/owner/absent","branch":"main","stage":"creating"});
    std::fs::write(
        work.join(".git/goat2-publish-intent.json"),
        journal.to_string(),
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver.lookup_absent.store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository","expectedAccount":"owner","reqId":"r2-absent","clientRequestId":"r2-absent","cwd":work,"threadId":thread_id,"provider":"github","repository":"owner/absent","visibility":"private","remoteName":"origin","protocol":"https"})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "r2-absent").await;
    assert_eq!(
        reply["ok"], true,
        "confirmed absence must allow one create: {reply}"
    );
    assert_eq!(driver.lookup_calls.load(Ordering::SeqCst), 1);
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        driver.publish_account_calls.load(Ordering::SeqCst),
        3,
        "account must be rechecked immediately before lookup and create"
    );
    assert_eq!(
        run_git(&work, &["rev-parse", "HEAD"]),
        run_git(&bare, &["rev-parse", "refs/heads/main"])
    );
    server.abort();
}

#[tokio::test]
async fn publish_unknown_public_existing_refuses_every_git_write() {
    const CHILD: &str = "GOAT_R2_PUBLISH_TRACE";
    if let Some(trace_path) = std::env::var_os(CHILD) {
        let trace = PathBuf::from(trace_path);
        let (root, _old_bare, work) = init_repo_with_origin();
        let bare = root.path().join("public-existing.git");
        std::fs::create_dir(&bare).unwrap();
        run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
        run_git(&work, &["remote", "remove", "origin"]);
        let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
        run_git(
            &work,
            &["config", &key, "https://github.com/owner/public-repo"],
        );
        let journal = json!({"version":1,"repository":"owner/public-repo","expectedAccount":"owner","visibility":"private","remoteName":"origin","protocol":"https","remoteUrl":"https://github.com/owner/public-repo","branch":"main","stage":"creating"});
        std::fs::write(
            work.join(".git/goat2-publish-intent.json"),
            journal.to_string(),
        )
        .unwrap();
        let data = tempfile::tempdir().unwrap();
        let backend = MockForgeBackend::with_detail(sample_detail(
            PullRequestChecksState::Passing,
            "success",
        ));
        let driver = MockPrDriver::new();
        driver.lookup_found.store(true, Ordering::SeqCst);
        driver.lookup_public.store(true, Ordering::SeqCst);
        let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
        let thread_id = start_thread(&host, &work).await;
        std::fs::write(&trace, "").unwrap();
        send_json(&mut ws, json!({"type":"publish_repository","expectedAccount":"owner","reqId":"r2-public","clientRequestId":"r2-public","cwd":work,"threadId":thread_id,"provider":"github","repository":"owner/public-repo","visibility":"private","remoteName":"origin","protocol":"https"})).await;
        let reply = recv_until(&mut ws, |v| v["reqId"] == "r2-public").await;
        std::fs::write(
            trace.with_extension("public"),
            std::fs::read(&trace).unwrap(),
        )
        .unwrap();
        std::fs::write(&trace, "").unwrap();
        driver.lookup_found.store(false, Ordering::SeqCst);
        send_json(&mut ws, json!({"type":"publish_repository","expectedAccount":"owner","reqId":"r2-error","clientRequestId":"r2-error","cwd":work,"threadId":thread_id,"provider":"github","repository":"owner/public-repo","visibility":"private","remoteName":"origin","protocol":"https"})).await;
        let error_reply = recv_until(&mut ws, |v| v["reqId"] == "r2-error").await;
        let fence: serde_json::Value = serde_json::from_slice(
            &std::fs::read(work.join(".git/goat2-publish-intent.json")).unwrap(),
        )
        .unwrap();
        std::fs::write(
            trace.with_extension("result"),
            json!({"reply":reply,"errorReply":error_reply,"fenceStage":fence["stage"],"createCalls":driver.publish_calls.load(Ordering::SeqCst)})
                .to_string(),
        )
        .unwrap();
        server.abort();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("git-trace.json");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "publish_unknown_public_existing_refuses_every_git_write",
        ])
        .env(CHILD, &trace)
        .env("GIT_TRACE2_EVENT", &trace)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "isolated trace test failed with {:?}",
        child.status.code()
    );
    let result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(trace.with_extension("result")).unwrap()).unwrap();
    let count_writes = |path: &Path| {
        let mut remote_add = 0;
        let mut pushes = 0;
        let mut remote_reads = 0;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if event["event"] != "start" {
                continue;
            }
            let args = event["argv"].as_array().cloned().unwrap_or_default();
            let words: Vec<_> = args.iter().filter_map(|v| v.as_str()).collect();
            if words.windows(2).any(|pair| pair == ["remote", "add"]) {
                remote_add += 1;
            }
            if words.last() == Some(&"remote") {
                remote_reads += 1;
            }
            if words.contains(&"push") {
                pushes += 1;
            }
        }
        (remote_add, pushes, remote_reads)
    };
    let (remote_add, pushes, remote_reads) = count_writes(&trace.with_extension("public"));
    assert!(
        remote_reads > 0,
        "Git tracing must observe the read-side remote check"
    );
    assert_eq!(
        (remote_add, pushes, result["createCalls"].as_u64().unwrap()),
        (0, 0, 0),
        "unknown public repository must cause no remote add, push or create"
    );
    assert_eq!(
        result["reply"]["ok"], false,
        "public repository must be refused"
    );
    assert!(
        result["reply"]["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .contains("public"),
        "the reported visibility must be shown"
    );
    let message = result["reply"]["error"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(message.contains("https://github.com/owner/public-repo"));
    assert!(message.contains("owner: owner"));
    assert!(message.contains("archived: no"));
    assert!(message.contains("Delete or rename"));
    let (error_add, error_push, error_reads) = count_writes(&trace);
    assert!(
        error_reads > 0,
        "Git tracing must observe the read-side remote check"
    );
    assert_eq!(
        (error_add, error_push),
        (0, 0),
        "failed lookup must not add a remote or push"
    );
    assert_eq!(
        result["errorReply"]["ok"], false,
        "lookup error must be refused"
    );
    assert!(
        result["errorReply"]["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("owner")
    );
    assert_eq!(
        result["fenceStage"], "creating",
        "lookup failure must retain the unknown-outcome fence"
    );
}

#[tokio::test]
async fn publish_unknown_create_is_reconciled_without_creating_again() {
    let (root, _old_bare, work) = init_repo_with_origin();
    let bare = root.path().join("unknown-published.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["remote", "remove", "origin"]);
    let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
    run_git(&work, &["config", &key, "https://github.com/owner/unknown"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver.publish_unknown.store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let mut frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"unknown", "clientRequestId":"unknown", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/unknown", "visibility":"private", "remoteName":"origin", "protocol":"https"});
    send_json(&mut ws, frame.clone()).await;
    let unknown = recv_until(&mut ws, |v| v["reqId"] == "unknown").await;
    assert_eq!(unknown["ok"], false, "{unknown}");
    let mut conflicting = frame.clone();
    conflicting["reqId"] = json!("same-key-changed-target");
    conflicting["repository"] = json!("owner/different");
    send_json(&mut ws, conflicting).await;
    let conflict = recv_until(&mut ws, |v| v["reqId"] == "same-key-changed-target").await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "changed arguments require a new request ID: {conflict}"
    );
    frame["reqId"] = json!("check");
    frame["clientRequestId"] = json!("check");
    send_json(&mut ws, frame.clone()).await;
    let unconfirmed = recv_until(&mut ws, |v| v["reqId"] == "check").await;
    assert_eq!(unconfirmed["ok"], false, "{unconfirmed}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        driver.lookup_calls.load(Ordering::SeqCst),
        1,
        "the unknown outcome must be checked"
    );
    frame["reqId"] = json!("confirm");
    frame["clientRequestId"] = json!("confirm");
    send_json(&mut ws, frame.clone()).await;
    let not_found = recv_until(&mut ws, |v| v["reqId"] == "confirm").await;
    assert_eq!(not_found["ok"], false, "{not_found}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(driver.lookup_calls.load(Ordering::SeqCst), 2);
    driver.lookup_found.store(true, Ordering::SeqCst);
    frame["reqId"] = json!("check-again");
    frame["clientRequestId"] = json!("check-again");
    send_json(&mut ws, frame).await;
    let resumed = recv_until(&mut ws, |v| v["reqId"] == "check-again").await;
    assert_eq!(
        resumed["ok"], false,
        "existing repositories must not be attached: {resumed}"
    );
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(driver.lookup_calls.load(Ordering::SeqCst), 3);
    assert!(run_git(&work, &["remote"]).is_empty());
    server.abort();
}

#[tokio::test]
async fn publish_caller_drop_cannot_start_a_second_create() {
    let (root, _old_bare, work) = init_repo_with_origin();
    let bare = root.path().join("drop-published.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["remote", "remove", "origin"]);
    let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
    run_git(&work, &["config", &key, "https://github.com/owner/drop"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let started = Arc::new(tokio::sync::Semaphore::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    driver.publish_unknown.store(true, Ordering::SeqCst);
    driver.lookup_found.store(true, Ordering::SeqCst);
    *driver.publish_gate.lock().unwrap() = Some((started.clone(), release.clone()));
    let (host, _ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let mut json = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"drop-first", "clientRequestId":"drop-first", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/drop", "visibility":"private", "remoteName":"origin", "protocol":"https"});
    let first: ClientFrame = serde_json::from_value(json.clone()).unwrap();
    let first_host = host.clone();
    let first_task = tokio::spawn(async move { first_host.command(first).await });
    started.acquire().await.unwrap().forget();
    first_task.abort();
    assert!(first_task.await.unwrap_err().is_cancelled());
    json["reqId"] = json!("drop-retry");
    json["clientRequestId"] = json!("drop-retry");
    let retry: ClientFrame = serde_json::from_value(json).unwrap();
    let retry_host = host.clone();
    let retry_task = tokio::spawn(async move { retry_host.command(retry).await });
    release.add_permits(1);
    let reply = retry_task.await.unwrap();
    assert!(
        reply.is_err(),
        "an existing repository after an unknown creation must not be attached: {reply:?}"
    );
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn publish_refuses_account_switch_immediately_before_create() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver
        .switch_account_on_second_check
        .store(true, Ordering::SeqCst);
    driver
        .lock_config_after_create
        .store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let mut frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"switched", "clientRequestId":"switched", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"organization/example", "visibility":"private", "remoteName":"origin", "protocol":"https"});
    send_json(&mut ws, frame.clone()).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "switched").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 0);
    driver
        .switch_account_on_second_check
        .store(false, Ordering::SeqCst);
    driver
        .lock_config_after_create
        .store(true, Ordering::SeqCst);
    frame["reqId"] = json!("recovered");
    frame["clientRequestId"] = json!("recovered");
    send_json(&mut ws, frame).await;
    let partial = recv_until(&mut ws, |v| v["reqId"] == "recovered").await;
    assert_eq!(partial["ok"], false, "{partial}");
    assert_eq!(
        driver.publish_calls.load(Ordering::SeqCst),
        1,
        "prepared intent must remain retryable"
    );
    server.abort();
}

#[tokio::test]
async fn publish_refuses_when_gh_account_changed() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver
        .lock_config_after_create
        .store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"other-user", "reqId":"account", "clientRequestId":"account", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"organization/example", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "account").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(
        driver.publish_calls.load(Ordering::SeqCst),
        0,
        "account mismatch must refuse before creation"
    );
    server.abort();
}

#[tokio::test]
async fn publish_rechecks_remote_after_slow_preflight() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver.add_remote_during_ready.store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"race", "clientRequestId":"race", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "race").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(
        driver.publish_calls.load(Ordering::SeqCst),
        0,
        "provider must not be called after a remote appeared"
    );
    server.abort();
}

#[tokio::test]
async fn publish_resumes_after_remote_add_failure_and_refuses_changed_target() {
    let (root, _old_bare, work) = init_repo_with_origin();
    let bare = root.path().join("published.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["remote", "remove", "origin"]);
    let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
    run_git(&work, &["config", &key, "https://github.com/owner/example"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    driver
        .lock_config_after_create
        .store(true, Ordering::SeqCst);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let mut frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"first", "clientRequestId":"first", "cwd":work, "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"});
    send_json(&mut ws, frame.clone()).await;
    let failed = recv_until(&mut ws, |v| v["reqId"] == "first").await;
    assert_eq!(failed["ok"], false, "{failed}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    std::fs::remove_file(work.join(".git/config.lock")).unwrap();
    send_json(&mut ws, json!({"type":"git_status", "reqId":"pending-status", "clientRequestId":"pending-status", "cwd":work, "threadId":thread_id})).await;
    let pending = recv_until(&mut ws, |v| v["reqId"] == "pending-status").await;
    assert_eq!(
        pending["value"]["gitStatus"]["publishPending"]["repository"], "owner/example",
        "{pending}"
    );
    drop(ws);
    host.shutdown().await;
    server.abort();
    let _ = server.await;
    drop(host);
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (_reopened_host, mut ws, server) =
        start_ws_host(data.path(), backend, driver.clone()).await;
    frame["reqId"] = json!("changed");
    frame["clientRequestId"] = json!("changed");
    frame["repository"] = json!("owner/other");
    send_json(&mut ws, frame.clone()).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "changed").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(
        denied["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("https://github.com/owner/example"),
        "{denied}"
    );
    assert_eq!(
        driver.publish_calls.load(Ordering::SeqCst),
        1,
        "a changed target must never create a second repository"
    );
    frame["reqId"] = json!("resume");
    frame["clientRequestId"] = json!("resume");
    frame["repository"] = json!("owner/example");
    send_json(&mut ws, frame.clone()).await;
    let resumed = recv_until(&mut ws, |v| v["reqId"] == "resume").await;
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    frame["reqId"] = json!("resume-same-id");
    frame["clientRequestId"] = json!("first");
    send_json(&mut ws, frame).await;
    let replay = recv_until(&mut ws, |v| v["reqId"] == "resume-same-id").await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        run_git(&work, &["rev-parse", "HEAD"]),
        run_git(&bare, &["rev-parse", "refs/heads/main"])
    );
    server.abort();
}

#[tokio::test]
async fn publish_repository_refuses_credentialed_provider_url_without_echoing_it() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    *driver.publish_url_override.lock().unwrap() =
        Some("https://user:CANARY_SECRET@github.com/owner/example".into());
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"redact", "clientRequestId":"redact", "cwd":work.to_string_lossy(), "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "redact").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!reply.to_string().contains("CANARY_SECRET"));
    assert!(run_git(&work, &["remote"]).is_empty());
    server.abort();
}

#[tokio::test]
async fn publish_empty_repository_adds_remote_without_push() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["remote", "remove", "origin"]);
    run_git(&work, &["checkout", "--orphan", "empty"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"empty", "clientRequestId":"empty", "cwd":work.to_string_lossy(), "threadId":thread_id, "provider":"github", "repository":"owner/empty", "visibility":"private", "remoteName":"origin", "protocol":"https"})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "empty").await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"]["publishRepository"]["status"],
        "remote_added"
    );
    assert_eq!(
        run_git(&work, &["remote", "get-url", "origin"]),
        "https://github.com/owner/empty"
    );
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn publish_repository_creates_remote_pushes_and_deduplicates() {
    let (root, _old_bare, work) = init_repo_with_origin();
    let bare = root.path().join("published.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "--initial-branch=main"]);
    run_git(&work, &["remote", "remove", "origin"]);
    let key = format!("url.{}.insteadOf", bare.to_str().unwrap());
    run_git(&work, &["config", &key, "https://github.com/owner/example"]);
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let mut frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"publish", "clientRequestId":"publish", "cwd":work.to_string_lossy(), "threadId":thread_id, "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"https"});
    let mut invalid = frame.clone();
    invalid["reqId"] = json!("invalid-remote");
    invalid["clientRequestId"] = json!("invalid-remote");
    invalid["remoteName"] = json!("..");
    send_json(&mut ws, invalid).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "invalid-remote").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 0);
    send_json(&mut ws, frame.clone()).await;
    let published = recv_until(&mut ws, |v| v["reqId"] == "publish").await;
    assert_eq!(published["ok"], true, "{published}");
    assert_eq!(published["value"]["publishRepository"]["status"], "pushed");
    assert_eq!(
        run_git(&work, &["rev-parse", "HEAD"]),
        run_git(&bare, &["rev-parse", "refs/heads/main"])
    );
    assert_eq!(
        run_git(
            &work,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}"
            ]
        ),
        "origin/main"
    );
    frame["reqId"] = json!("replay");
    send_json(&mut ws, frame.clone()).await;
    let replay = recv_until(&mut ws, |v| v["reqId"] == "replay").await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *driver.last_publish.lock().unwrap(),
        Some((
            "owner/example".into(),
            goat2_contracts::PublishVisibility::Private
        ))
    );
    frame["reqId"] = json!("existing");
    frame["clientRequestId"] = json!("existing");
    send_json(&mut ws, frame).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "existing").await;
    assert_eq!(
        denied["ok"], true,
        "a completed fenced publish is idempotent: {denied}"
    );
    assert_eq!(driver.publish_calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn publish_repository_requires_thread_or_explicit_intent() {
    let frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"publish", "clientRequestId":"publish", "cwd":"/work", "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"ssh"});
    assert!(
        serde_json::from_value::<ClientFrame>(frame).is_ok(),
        "publish_repository must be a supported client frame"
    );
    let (_dir, _origin, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let _thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"publish", "clientRequestId":"publish", "cwd":work.to_string_lossy(), "provider":"github", "repository":"owner/example", "visibility":"private", "remoteName":"origin", "protocol":"ssh"})).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "publish").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(denied["error"]["reason"], "not_allowed", "{denied}");
    server.abort();
}

#[tokio::test]
async fn git_init_initializes_thread_workspace_and_requires_intent() {
    let frame = json!({"type":"git_init", "reqId":"init", "clientRequestId":"init", "cwd":"/work", "threadId":"thread"});
    assert!(
        serde_json::from_value::<ClientFrame>(frame).is_ok(),
        "git_init must be a supported client frame"
    );
    let work = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, work.path()).await;
    let cwd = work.path().to_string_lossy().into_owned();

    send_json(
        &mut ws,
        json!({"type":"git_init", "reqId":"no-intent", "clientRequestId":"no-intent", "cwd":cwd}),
    )
    .await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "no-intent").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(!work.path().join(".git").exists());

    // A relative folder is refused as such, never resolved against the host's own folder first.
    send_json(
        &mut ws,
        json!({"type":"git_init", "reqId":"relative", "clientRequestId":"relative", "cwd":".", "threadId":thread_id}),
    )
    .await;
    let relative = recv_until(&mut ws, |v| v["reqId"] == "relative").await;
    assert_eq!(relative["ok"], false, "{relative}");
    assert!(
        relative.to_string().contains("absolute"),
        "relative cwd must be refused as not absolute: {relative}"
    );

    send_json(&mut ws, json!({"type":"git_init", "reqId":"init", "clientRequestId":"init", "cwd":cwd, "threadId":thread_id})).await;
    let initialized = recv_until(&mut ws, |v| v["reqId"] == "init").await;
    assert_eq!(initialized["ok"], true, "{initialized}");
    send_json(&mut ws, json!({"type":"git_status", "reqId":"status", "clientRequestId":"status", "cwd":cwd, "threadId":thread_id})).await;
    let status = recv_until(&mut ws, |v| v["reqId"] == "status").await;
    assert_eq!(status["value"]["gitStatus"]["isRepo"], true, "{status}");
    std::fs::remove_dir_all(work.path().join(".git")).unwrap();
    send_json(&mut ws, json!({"type":"git_init", "reqId":"replay", "clientRequestId":"init", "cwd":cwd, "threadId":thread_id})).await;
    let replay = recv_until(&mut ws, |v| v["reqId"] == "replay").await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert!(
        !work.path().join(".git").exists(),
        "replay must not run git init twice"
    );
    server.abort();
}

#[tokio::test]
async fn git_apply_patch_stages_and_reverts_one_hunk_over_the_wire() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(&work, &["config", "core.autocrlf", "false"]);
    std::fs::write(work.join("README.md"), "# initial\nkeep\n").unwrap();
    run_git(&work, &["commit", "-am", "two lines"]);
    std::fs::write(work.join("README.md"), "# changed\nkeep\n").unwrap();
    let patch = "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1,2 +1,2 @@\n-# initial\n+# changed\n keep\n";
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();
    let apply = |req: &str, action: &str, thread: Option<&str>| {
        let mut frame = json!({"type": "git_apply_patch", "reqId": req, "clientRequestId": req, "cwd": cwd, "patch": patch, "action": action});
        if let Some(thread) = thread {
            frame["threadId"] = json!(thread);
        }
        frame
    };

    // A Git write names a thread or says it means only the folder.
    send_json(&mut ws, apply("no-intent", "stage", None)).await;
    let denied = recv_until(&mut ws, |v| v["reqId"] == "no-intent").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(run_git(&work, &["diff", "--cached"]), "");

    send_json(&mut ws, apply("stage", "stage", Some(&thread_id))).await;
    let staged = recv_until(&mut ws, |v| v["reqId"] == "stage").await;
    assert_eq!(staged["ok"], true, "{staged}");
    assert_eq!(
        staged["value"]["gitApplyPatch"]["files"],
        json!(["README.md"])
    );
    assert!(run_git(&work, &["diff", "--cached"]).contains("+# changed"));

    send_json(&mut ws, apply("unstage", "unstage", Some(&thread_id))).await;
    let unstaged = recv_until(&mut ws, |v| v["reqId"] == "unstage").await;
    assert_eq!(unstaged["ok"], true, "{unstaged}");
    assert_eq!(run_git(&work, &["diff", "--cached"]), "");

    send_json(&mut ws, apply("revert", "revert", Some(&thread_id))).await;
    let reverted = recv_until(&mut ws, |v| v["reqId"] == "revert").await;
    assert_eq!(reverted["ok"], true, "{reverted}");
    assert_eq!(
        std::fs::read_to_string(work.join("README.md")).unwrap(),
        "# initial\nkeep\n"
    );

    // The same revert again no longer applies and changes nothing.
    send_json(&mut ws, apply("stale", "revert", Some(&thread_id))).await;
    let stale = recv_until(&mut ws, |v| v["reqId"] == "stale").await;
    assert_eq!(stale["error"]["reason"], "patch_does_not_apply", "{stale}");
    assert_eq!(
        std::fs::read_to_string(work.join("README.md")).unwrap(),
        "# initial\nkeep\n"
    );
    server.abort();
}

#[tokio::test]
async fn git_status_does_not_report_a_disappeared_folder_as_non_repo() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let result = goat2_host::forge::git_actions::read_git_status(
        &goat2_host::worktree::git::Git::default(),
        &missing,
    )
    .await;
    assert!(
        matches!(result, Err(GitActionError::Unavailable(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn git_status_distinguishes_missing_workspace_from_unknown_and_non_repo() {
    let (repo, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();
    let moved = repo.path().join("moved");
    std::fs::rename(&work, &moved).unwrap();
    std::fs::create_dir(repo.path().join("unknown")).unwrap();
    for (id, path) in [
        ("missing", cwd.clone()),
        (
            "unknown",
            repo.path().join("unknown").to_string_lossy().into_owned(),
        ),
    ] {
        send_json(&mut ws, json!({"type":"git_status", "reqId":id, "clientRequestId":id, "cwd":path, "threadId":thread_id})).await;
        let response = recv_until(&mut ws, |v| v["reqId"] == id).await;
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(
            response["error"]["reason"],
            if id == "missing" {
                "not_available"
            } else {
                "not_allowed"
            },
            "{response}"
        );
    }
    std::fs::create_dir(&work).unwrap();
    send_json(&mut ws, json!({"type":"git_status", "reqId":"plain", "clientRequestId":"plain", "cwd":cwd, "threadId":thread_id})).await;
    let plain = recv_until(&mut ws, |v| v["reqId"] == "plain").await;
    assert_eq!(plain["value"]["gitStatus"]["isRepo"], false, "{plain}");
    std::fs::remove_dir(&work).unwrap();
    std::fs::rename(&moved, &work).unwrap();
    send_json(&mut ws, json!({"type":"git_status", "reqId":"restored", "clientRequestId":"restored", "cwd":cwd, "threadId":thread_id})).await;
    let restored = recv_until(&mut ws, |v| v["reqId"] == "restored").await;
    assert_eq!(restored["value"]["gitStatus"]["isRepo"], true, "{restored}");
    server.abort();
}

#[tokio::test]
async fn s12_commit_push_create_pr_dedupe_and_thread_pr_link_over_ws() {
    let (_repo_dir, bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Pending, "pending"));
    let pr_driver = MockPrDriver::new();

    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;
    // Zero startup forge I/O.
    assert_eq!(backend.summary_calls.load(Ordering::SeqCst), 0);
    assert_eq!(backend.detail_calls.load(Ordering::SeqCst), 0);
    assert_eq!(backend.provider_calls.load(Ordering::SeqCst), 0);

    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // Checkout a feature branch and make an uncommitted change.
    run_git(&work, &["checkout", "-b", "feat/s12"]);
    std::fs::write(work.join("feature.txt"), "hello forge\nsecond line\n").unwrap();

    // 1. git_status reports uncommitted file, no upstream, no PR.
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "st1",
            "clientRequestId": "st-key-1",
            "cwd": cwd,
            "threadId": thread_id,
        }),
    )
    .await;
    let st = recv_until(&mut ws, |v| v["reqId"] == "st1").await;
    assert_eq!(st["ok"], true, "{st}");
    let gs = &st["value"]["gitStatus"];
    assert_eq!(gs["isRepo"], true);
    assert_eq!(gs["refName"], "feat/s12");
    assert_eq!(gs["hasPrimaryRemote"], true);
    assert_eq!(gs["hasUpstream"], false);
    assert_eq!(gs["hasWorkingTreeChanges"], true);
    assert_eq!(gs["pr"], Value::Null);

    // 2. git_run_action (commit_push_pr): commits, pushes to bare origin, creates PR, links thread.
    let action_frame = json!({
        "type": "git_run_action",
        "reqId": "act1",
        "clientRequestId": "act-key-1",
        "cwd": cwd,
        "action": "commit_push_pr",
        "commitMessage": "feat: add feature file\n\nDetailed body.",
        "prTitle": "Wire forge host",
        "prBody": "PR description",
        "prBaseBranch": "main",
        "threadId": thread_id,
    });
    send_json(&mut ws, action_frame.clone()).await;
    let act = recv_command_result(&mut ws, "act1").await;
    assert_eq!(act["ok"], true, "{act}");
    let ga = &act["value"]["gitAction"];
    assert_eq!(ga["action"], "commit_push_pr");
    assert_eq!(ga["branch"]["status"], "skipped_not_requested");
    assert_eq!(ga["commit"]["status"], "created");
    assert_eq!(ga["commit"]["subject"], "feat: add feature file");
    let sha = ga["commit"]["commitSha"].as_str().unwrap().to_owned();
    assert_eq!(ga["push"]["status"], "pushed");
    assert_eq!(ga["push"]["upstreamBranch"], "origin/feat/s12");
    assert_eq!(ga["push"]["setUpstream"], true);
    assert_eq!(ga["pr"]["status"], "created");
    assert_eq!(ga["pr"]["number"], 42);
    assert_eq!(ga["pr"]["url"], "https://github.com/owner/repo/pull/42");
    assert_eq!(pr_driver.created_calls.load(Ordering::SeqCst), 1);

    // Verify bare origin actually received the pushed commit!
    let remote_sha = run_git(&bare, &["rev-parse", "refs/heads/feat/s12"]);
    assert_eq!(remote_sha, sha);

    // 3. Dedupe replay with same clientRequestId + same args does NOT re-run commit/push/PR.
    let mut replay = action_frame.clone();
    replay["reqId"] = json!("act1-replay");
    send_json(&mut ws, replay).await;
    let act_replay = recv_until(&mut ws, |v| v["reqId"] == "act1-replay").await;
    assert_eq!(act_replay["ok"], true, "{act_replay}");
    assert_eq!(act_replay["value"]["deduped"], true);
    assert_eq!(act_replay["value"]["gitAction"]["commit"]["commitSha"], sha);
    assert_eq!(pr_driver.created_calls.load(Ordering::SeqCst), 1);

    // 4. Same clientRequestId + different args -> idempotency_conflict.
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "act1-conflict",
            "clientRequestId": "act-key-1",
            "cwd": cwd,
            "action": "push",
        }),
    )
    .await;
    let conflict = recv_until(&mut ws, |v| v["reqId"] == "act1-conflict").await;
    assert_eq!(conflict["ok"], false, "{conflict}");
    assert_eq!(conflict["error"]["reason"], "idempotency_conflict");

    // 5. thread_pull_request returns the linked PR summary + detail/checks.
    send_json(
        &mut ws,
        json!({
            "type": "thread_pull_request",
            "reqId": "tpr1",
            "clientRequestId": "tpr-key-1",
            "threadId": thread_id,
        }),
    )
    .await;
    let tpr = recv_until(&mut ws, |v| v["reqId"] == "tpr1").await;
    assert_eq!(tpr["ok"], true, "{tpr}");
    assert_eq!(
        tpr["value"]["threadPullRequest"]["pullRequest"]["number"],
        42
    );
    assert_eq!(
        tpr["value"]["threadPullRequest"]["detail"]["checks"][0]["name"],
        "ci/rust"
    );

    // 6. git_status with includePr: true now shows clean tree, upstream set, and linked PR.
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "st2",
            "clientRequestId": "st-key-2",
            "cwd": cwd,
            "threadId": thread_id,
            "includePr": true,
        }),
    )
    .await;
    let st2 = recv_until(&mut ws, |v| v["reqId"] == "st2").await;
    assert_eq!(st2["ok"], true, "{st2}");
    let gs2 = &st2["value"]["gitStatus"];
    assert_eq!(gs2["hasWorkingTreeChanges"], false);
    assert_eq!(gs2["hasUpstream"], true);
    assert_eq!(gs2["aheadCount"], 0);
    assert_eq!(gs2["pr"]["number"], 42);

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn subscribe_pull_request_refreshes_on_push_and_closes_lease_on_unsubscribe() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Pending, "pending"));
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;

    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();
    run_git(&work, &["checkout", "-b", "feat/s12"]);
    std::fs::write(work.join("a.txt"), "v1\n").unwrap();

    // Commit, push, and link PR #42.
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "setup",
            "clientRequestId": "setup-key",
            "cwd": cwd,
            "action": "commit_push_pr",
            // An explicit PR title and body keep this test independent of whether the host
            // text generator is ready yet (provider probe timing).
            "prTitle": "Forge wiring test PR",
            "prBody": "Forge wiring test body.",
            "commitMessage": "feat: initial",
            "threadId": thread_id,
        }),
    )
    .await;
    let setup = recv_command_result(&mut ws, "setup").await;
    assert_eq!(setup["ok"], true, "{setup}");

    // Subscribe to PR #42 -> opens visibility lease and receives initial pending checks.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_pull_request",
            "subId": "pr-sub-1",
            "cwd": cwd,
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42
            },
            "threadId": thread_id,
        }),
    )
    .await;
    let first = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_changed" && v["subId"] == "pr-sub-1"
    })
    .await;
    assert_eq!(first["detail"]["summary"]["checksState"], "pending");
    assert_eq!(host.forge().active_surface_count(), 1);

    // Update backend checks to passing and trigger a push -> immediate invalidation & refresh
    // (poll interval is 600s, so this proves event-driven push invalidation without sleeping!).
    backend.set_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    std::fs::write(work.join("a.txt"), "v2\n").unwrap();
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "push2",
            "clientRequestId": "push2-key",
            "cwd": cwd,
            "action": "commit_push",
            "commitMessage": "fix: pass checks",
            "threadId": thread_id,
        }),
    )
    .await;
    let updated = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_changed"
            && v["subId"] == "pr-sub-1"
            && v["detail"]["summary"]["checksState"] == "passing"
    })
    .await;
    assert_eq!(updated["detail"]["checks"][0]["status"], "success");

    // Unsubscribe closes the ForgeService visibility lease immediately.
    send_json(
        &mut ws,
        json!({ "type": "unsubscribe", "subId": "pr-sub-1" }),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while host.forge().active_surface_count() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "surface lease did not close after unsubscribe"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(host.forge().active_surface_count(), 0);

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn forge_providers_and_pull_request_get_reads_and_conflicts() {
    let workspace = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let mut detail = sample_detail(PullRequestChecksState::Passing, "success");
    detail.maintainer_can_modify = Some(false);
    detail.can_edit_maintainer_edits = Some(true);
    detail.merge_state_status = Some(goat2_host::forge::protocol::MergeStateStatus::Blocked);
    detail.behind_by = Some(3);
    let backend = MockForgeBackend::with_detail(detail);
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;
    let _thread_id = start_thread(&host, workspace.path()).await;

    // 1. forge_providers
    send_json(
        &mut ws,
        json!({
            "type": "forge_providers",
            "reqId": "fp1",
            "clientRequestId": "fp-key",
        }),
    )
    .await;
    let fp = recv_until(&mut ws, |v| v["reqId"] == "fp1").await;
    assert_eq!(fp["ok"], true, "{fp}");
    assert_eq!(fp["value"]["forgeProviders"][0]["kind"], "github");
    assert_eq!(
        fp["value"]["forgeProviders"][0]["tokenDiagnostics"],
        json!({"kind":"classic", "missingScopes":["workflow"]})
    );
    assert_eq!(
        fp["value"]["forgeProviders"][0]["publishAuth"]["status"],
        "authenticated"
    );
    assert_eq!(
        fp["value"]["forgeProviders"][0]["publishAuth"]["account"],
        "owner"
    );
    assert_eq!(
        fp["value"]["forgeProviders"][0]["auth"]["status"],
        "authenticated"
    );

    // 2. pull_request_get (summary cached, then refresh bypasses cache)
    let cwd = workspace.path().to_string_lossy().into_owned();
    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "pg1",
            "clientRequestId": "pg-key",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "includeDetail": false,
        }),
    )
    .await;
    let pg1 = recv_until(&mut ws, |v| v["reqId"] == "pg1").await;
    assert_eq!(pg1["ok"], true, "{pg1}");
    assert_eq!(pg1["value"]["pullRequest"]["number"], 42);
    assert!(pg1["value"].get("pullRequestDetail").is_none());
    assert_eq!(backend.summary_calls.load(Ordering::SeqCst), 1);

    // Identical repeat with same clientRequestId succeeds (read reservation allows identical repeat)
    // and hits ForgeService cache (still 1 backend call).
    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "pg2",
            "clientRequestId": "pg-key",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "includeDetail": false,
        }),
    )
    .await;
    let pg2 = recv_until(&mut ws, |v| v["reqId"] == "pg2").await;
    assert_eq!(pg2["ok"], true, "{pg2}");
    assert_eq!(backend.summary_calls.load(Ordering::SeqCst), 1);

    // Same clientRequestId with different args -> idempotency_conflict.
    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "pg3",
            "clientRequestId": "pg-key",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "includeDetail": true,
        }),
    )
    .await;
    let pg3 = recv_until(&mut ws, |v| v["reqId"] == "pg3").await;
    assert_eq!(pg3["ok"], false, "{pg3}");
    assert_eq!(pg3["error"]["reason"], "idempotency_conflict");

    // Fresh detail read with refresh: true.
    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "pg4",
            "clientRequestId": "pg-key-detail",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "includeDetail": true,
            "refresh": true,
        }),
    )
    .await;
    let pg4 = recv_until(&mut ws, |v| v["reqId"] == "pg4").await;
    assert_eq!(pg4["ok"], true, "{pg4}");
    assert_eq!(pg4["value"]["pullRequestDetail"]["headSha"], "deadbeef");
    assert_eq!(
        pg4["value"]["pullRequestDetail"]["maintainerCanModify"],
        false
    );
    assert_eq!(
        pg4["value"]["pullRequestDetail"]["canEditMaintainerEdits"],
        true
    );
    assert_eq!(
        pg4["value"]["pullRequestDetail"]["mergeStateStatus"],
        "BLOCKED"
    );
    assert_eq!(pg4["value"]["pullRequestDetail"]["behindBy"], 3);
    assert_eq!(backend.detail_calls.load(Ordering::SeqCst), 1);

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn issue_search_is_scoped_to_workspace_repository() {
    let workspace = tempfile::tempdir().unwrap();
    run_git(workspace.path(), &["init"]);
    run_git(
        workspace.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, workspace.path()).await;
    let frame = json!({"type":"issue_search","reqId":"search","clientRequestId":"search","cwd":workspace.path(),"threadId":thread_id,"input":{"state":"open","query":"cache","labels":["bug"],"assignedToMe":true,"page":1}});
    send_json(&mut ws, frame.clone()).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "search").await;
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(
        response["value"]["issueSearch"]["items"][0]["repository"],
        "owner/repo"
    );
    let mut recheck = frame.clone();
    recheck["reqId"] = "recheck".into();
    recheck["clientRequestId"] = "recheck".into();
    recheck["input"] = json!({"state":"open","query":"","labels":[],"assignedToMe":false,"page":1,"createdSince":"2026-12-08T12:00:00Z","expectedAccountId":"viewer-1","expectedHost":"github.com","expectedRepository":"owner/repo"});
    send_json(&mut ws, recheck.clone()).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "recheck").await;
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(
        response["value"]["issueSearch"]["items"][0]["state"],
        "closed"
    );
    recheck["reqId"] = "wrong-origin".into();
    recheck["clientRequestId"] = "wrong-origin".into();
    recheck["input"]["expectedRepository"] = "other/repo".into();
    send_json(&mut ws, recheck).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "wrong-origin").await;
    assert_eq!(response["ok"], false, "{response}");
    let mut over_bound = frame.clone();
    over_bound["reqId"] = "over-bound".into();
    over_bound["clientRequestId"] = "over-bound".into();
    over_bound["input"]["page"] = 34.into();
    send_json(&mut ws, over_bound).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "over-bound").await;
    assert_eq!(response["ok"], false, "{response}");
    let outside = tempfile::tempdir().unwrap();
    let mut denied = frame;
    denied["reqId"] = "outside".into();
    denied["clientRequestId"] = "outside".into();
    denied["cwd"] = json!(outside.path());
    send_json(&mut ws, denied).await;
    let response = recv_until(&mut ws, |v| v["reqId"] == "outside").await;
    assert_eq!(response["ok"], false, "{response}");
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn pr_reads_dispatch_over_websocket_and_reject_outside_cwd() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, workspace.path()).await;
    for (kind, field) in [
        ("issue_get", "issue"),
        ("issue_comments", "issueComments"),
        ("pull_request_check_log", "pullRequestCheckLog"),
        ("pull_request_workflow_runs", "pullRequestWorkflowRuns"),
        ("pull_request_deployments", "pullRequestDeployments"),
        ("pull_request_timeline", "pullRequestTimeline"),
        ("pull_request_viewed_files", "pullRequestViewedFiles"),
        ("pull_request_diff", "pullRequestDiff"),
        (
            "pull_request_diff_file_contents",
            "pullRequestDiffFileContents",
        ),
        ("pull_request_linked_threads", "pullRequestLinkedThreads"),
    ] {
        let mut frame = json!({"type":kind,"reqId":kind,"clientRequestId":kind,"cwd":workspace.path(),"threadId":thread_id,"pullRequest":{"host":"github.com","repository":"owner/repo","number":42}});
        if kind == "issue_get" || kind == "issue_comments" {
            frame["issue"] = frame
                .as_object_mut()
                .unwrap()
                .remove("pullRequest")
                .unwrap();
        }
        if kind == "issue_comments" {
            frame["page"] = 2.into();
        }
        if kind == "pull_request_check_log" {
            frame["checkUrl"] = "https://github.com/owner/repo/actions/runs/1/job/2".into();
        }
        if kind == "pull_request_workflow_runs" {
            frame["includeWorkflows"] = true.into();
        }
        if kind == "pull_request_diff_file_contents" {
            frame["changeType"] = "change".into();
            frame["oldPath"] = "a".into();
            frame["newPath"] = "a".into();
        }
        send_json(&mut ws, frame.clone()).await;
        let response = recv_until(&mut ws, |v| v["reqId"] == kind).await;
        assert_eq!(response["ok"], true, "{response}");
        assert!(response["value"].get(field).is_some(), "{response}");
        if kind == "issue_comments" {
            assert_eq!(
                response["value"][field]["items"][0]["body"],
                "Fixture comment"
            );
            let mut latest = frame.clone();
            latest["reqId"] = "latest-comments".into();
            latest["clientRequestId"] = "latest-comments".into();
            latest["page"] = 0.into();
            send_json(&mut ws, latest).await;
            let reply = recv_until(&mut ws, |v| v["reqId"] == "latest-comments").await;
            assert_eq!(reply["value"]["issueComments"]["page"], 2, "{reply}");
        }
        if kind == "issue_get" {
            assert_eq!(response["value"][field]["number"], 42);
            assert_eq!(response["value"][field]["title"], "Fixture issue");
            assert_eq!(
                response["value"][field]["url"],
                "https://github.com/owner/repo/issues/42"
            );
        }
        if kind == "pull_request_workflow_runs" {
            assert_eq!(
                response["value"][field]["workflows"][0]["inputs"][0]["type"],
                "choice"
            );
        }
        if kind == "pull_request_timeline" {
            let comment = &response["value"][field]["reviewThreads"][0]["comments"][0];
            assert_eq!(comment["originalStartLine"], 2);
            assert_eq!(comment["originalLine"], 2);
            assert!(comment["diffHunk"].as_str().unwrap().contains("+new"));
        }
        if kind == "pull_request_viewed_files" {
            assert_eq!(response["value"][field]["files"][0]["state"], "dismissed");
            assert_eq!(response["value"][field]["truncated"], true);
        }
        frame["reqId"] = format!("{kind}-replay").into();
        send_json(&mut ws, frame.clone()).await;
        let replay = recv_until(&mut ws, |v| v["reqId"] == format!("{kind}-replay")).await;
        assert_eq!(replay["ok"], true, "{replay}");
        frame["reqId"] = format!("{kind}-outside").into();
        frame["clientRequestId"] = format!("{kind}-outside").into();
        frame["cwd"] = json!(outside.path());
        send_json(&mut ws, frame).await;
        let denied = recv_until(&mut ws, |v| v["reqId"] == format!("{kind}-outside")).await;
        assert_eq!(denied["ok"], false, "{denied}");
    }
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn linked_pr_threads_include_store_metadata_over_websocket() {
    let workspace = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let project = host
        .command(ClientFrame::CreateProject {
            req_id: "project".into(),
            client_request_id: "project".into(),
            title: goat2_contracts::ProjectText::parse("Project").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&workspace.path().to_string_lossy()).unwrap(),
            ),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap()
        .project_created
        .unwrap()
        .project
        .id;
    let thread_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "linked-start".into(),
            client_request_id: "linked-start".into(),
            kind: ThreadKind::User,
            title: Some("Linked thread".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(workspace.path().to_string_lossy().into_owned()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: Some(project.clone()),
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.forge().link_thread_pr(
        thread_id.clone(),
        workspace.path().to_path_buf(),
        sample_detail(PullRequestChecksState::Passing, "success").summary,
    );
    host.store()
        .append(
            &thread_id,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    settled_override: Some(Some(goat2_contracts::SettledOverride::Settled)),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    assert!(host.store().card(&thread_id).unwrap().settled_at.is_none());
    send_json(&mut ws, json!({"type":"pull_request_linked_threads","reqId":"links","clientRequestId":"links","cwd":workspace.path(),"threadId":thread_id,"pullRequest":{"host":"github.com","repository":"owner/repo","number":42}})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "links").await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"]["pullRequestLinkedThreads"]["threads"],
        json!([{"id":thread_id,"projectId":project,"title":"Linked thread","archivedAt":null,"settled":true}])
    );
    let projectless = goat2_contracts::ThreadId::new(
        start_thread_keyed(&host, "projectless", workspace.path()).await,
    );
    host.forge().link_thread_pr(
        projectless.clone(),
        workspace.path().to_path_buf(),
        sample_detail(PullRequestChecksState::Passing, "success").summary,
    );
    let newest = std::cmp::max(thread_id.clone(), projectless.clone());
    host.store()
        .append(
            &newest,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    title: Some("Newest".into()),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let older = if newest == thread_id {
        &projectless
    } else {
        &thread_id
    };
    assert!(
        host.store().card(&newest).unwrap().updated_at
            > host.store().card(older).unwrap().updated_at
    );
    send_json(&mut ws, json!({"type":"pull_request_linked_threads","reqId":"links-order","clientRequestId":"links-order","cwd":workspace.path(),"pullRequest":{"host":"github.com","repository":"owner/repo","number":42}})).await;
    let ordered = recv_until(&mut ws, |v| v["reqId"] == "links-order").await;
    let rows = ordered["value"]["pullRequestLinkedThreads"]["threads"]
        .as_array()
        .unwrap();
    assert_eq!(rows.len(), 2, "{ordered}");
    assert_eq!(rows[0]["id"], newest.as_str());
    assert_eq!(
        rows.iter()
            .find(|row| row["id"] == projectless.as_str())
            .unwrap()["projectId"],
        Value::Null
    );
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn local_git_action_edge_cases_match_v1() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let plain = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;
    let _plain_thread = start_thread_keyed(&host, "plain-t", plain.path()).await;
    let _work_thread = start_thread_keyed(&host, "work-t", &work).await;

    // 1. Non-repo folder -> isRepo: false.
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "nonrepo",
            "clientRequestId": "nr-1",
            "cwd": plain.path().to_string_lossy(),
        }),
    )
    .await;
    let nr = recv_until(&mut ws, |v| v["reqId"] == "nonrepo").await;
    assert_eq!(nr["ok"], true, "{nr}");
    assert_eq!(nr["value"]["gitStatus"]["isRepo"], false);

    let cwd = work.to_string_lossy().into_owned();

    // 2. featureBranch without commit action -> invalid_request (v1 GitManager.ts:2974-2980).
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "fb-bad",
            "clientRequestId": "fb-bad",
            "cwd": cwd,
            "action": "push",
            "featureBranch": true,
            "branchName": "feat/nope",
        }),
    )
    .await;
    let fb_bad = recv_until(&mut ws, |v| v["reqId"] == "fb-bad").await;
    assert_eq!(fb_bad["ok"], false);
    assert_eq!(fb_bad["error"]["code"], "invalid_request");

    // 3. Clean tree commit -> skipped_no_changes; up-to-date push -> skipped_up_to_date.
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "clean-cp",
            "clientRequestId": "clean-cp",
            "cwd": cwd,
            "action": "commit_push",
        }),
    )
    .await;
    let clean = recv_command_result(&mut ws, "clean-cp").await;
    assert_eq!(clean["ok"], true, "{clean}");
    assert_eq!(
        clean["value"]["gitAction"]["commit"]["status"],
        "skipped_no_changes"
    );
    assert_eq!(
        clean["value"]["gitAction"]["push"]["status"],
        "skipped_up_to_date"
    );

    // 4. featureBranch: true + selective filePaths commits only the chosen file on new branch.
    std::fs::write(work.join("one.txt"), "one\n").unwrap();
    std::fs::write(work.join("two.txt"), "two\n").unwrap();
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "sel",
            "clientRequestId": "sel",
            "cwd": cwd,
            "action": "commit_push_pr",
            // An explicit PR title and body keep this test independent of whether the host
            // text generator is ready yet (provider probe timing).
            "prTitle": "Forge wiring test PR",
            "prBody": "Forge wiring test body.",
            "commitMessage": "feat: only one",
            "featureBranch": true,
            "branchName": "feat/selective",
            "filePaths": ["one.txt"],
        }),
    )
    .await;
    let sel = recv_command_result(&mut ws, "sel").await;
    assert_eq!(sel["ok"], true, "{sel}");
    assert_eq!(sel["value"]["gitAction"]["branch"]["status"], "created");
    assert_eq!(
        sel["value"]["gitAction"]["branch"]["name"],
        "feat/selective"
    );
    assert_eq!(sel["value"]["gitAction"]["commit"]["status"], "created");
    assert_eq!(sel["value"]["gitAction"]["pr"]["status"], "created");
    // two.txt remains uncommitted!
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "after-sel",
            "clientRequestId": "after-sel",
            "cwd": cwd,
        }),
    )
    .await;
    let after_sel = recv_until(&mut ws, |v| v["reqId"] == "after-sel").await;
    assert_eq!(
        after_sel["value"]["gitStatus"]["hasWorkingTreeChanges"],
        true
    );
    assert_eq!(
        after_sel["value"]["gitStatus"]["workingTree"]["files"][0]["path"],
        "two.txt"
    );

    // 5. Running create_pr again when an open PR already exists -> opened_existing (no 2nd create).
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "existing-pr",
            "clientRequestId": "existing-pr",
            "cwd": cwd,
            "action": "create_pr",
            // An explicit PR title and body keep this test independent of whether the host
            // text generator is ready yet (provider probe timing).
            "prTitle": "Forge wiring test PR",
            "prBody": "Forge wiring test body.",
        }),
    )
    .await;
    let existing = recv_command_result(&mut ws, "existing-pr").await;
    assert_eq!(existing["ok"], true, "{existing}");
    assert_eq!(
        existing["value"]["gitAction"]["pr"]["status"],
        "opened_existing"
    );
    assert_eq!(pr_driver.created_calls.load(Ordering::SeqCst), 1);

    // 6. Option-like file path refused.
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "opt-path",
            "clientRequestId": "opt-path",
            "cwd": cwd,
            "action": "commit",
            "commitMessage": "bad",
            "filePaths": ["--all"],
        }),
    )
    .await;
    let opt = recv_until(&mut ws, |v| v["reqId"] == "opt-path").await;
    assert_eq!(opt["ok"], false);
    assert_eq!(opt["error"]["code"], "invalid_request");

    // 7. Detached HEAD refuses push (v1 GitManager.ts:2993-2999).
    let head_sha = run_git(&work, &["rev-parse", "HEAD"]);
    run_git(&work, &["checkout", "--detach", &head_sha]);
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "det-push",
            "clientRequestId": "det-push",
            "cwd": cwd,
            "action": "push",
        }),
    )
    .await;
    let det = recv_until(&mut ws, |v| v["reqId"] == "det-push").await;
    assert_eq!(det["ok"], false);
    assert_eq!(det["error"]["code"], "failed_precondition");

    // 8. index.lock present refuses git_status cleanly (v1 GitVcsDriverCore.ts:2061-2084).
    let git_dir = run_git(&work, &["rev-parse", "--git-dir"]);
    let lock_path = work.join(git_dir).join("index.lock");
    std::fs::write(&lock_path, "").unwrap();
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "locked",
            "clientRequestId": "locked",
            "cwd": cwd,
        }),
    )
    .await;
    let locked = recv_until(&mut ws, |v| v["reqId"] == "locked").await;
    std::fs::remove_file(&lock_path).unwrap();
    assert_eq!(locked["ok"], false);
    assert_eq!(locked["error"]["code"], "failed_precondition");

    host.shutdown().await;
    server.abort();
}

// =========================================================================
// Round 1 Blocker Regression Tests (P0 #1-#3, P1 #4-#7)
// =========================================================================

#[tokio::test]
async fn p0_1_workspace_confinement_and_thread_binding() {
    let (_a_dir, _a_bare, work_a) = init_repo_with_origin();
    let (_b_dir, _b_bare, work_b) = init_repo_with_origin();
    let (_out_dir, _out_bare, outside) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;

    let thread_a = start_thread_keyed(&host, "t-a", &work_a).await;
    let thread_b = start_thread_keyed(&host, "t-b", &work_b).await;

    let out_cwd = outside.to_string_lossy().into_owned();
    let a_cwd = work_a.to_string_lossy().into_owned();
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"no-origin","clientRequestId":"no-origin","cwd":a_cwd,"state":"all","involvement":"all","limit":20})).await;
    let no_origin = recv_until(&mut ws, |v| v["reqId"] == "no-origin").await;
    assert_eq!(no_origin["error"]["reason"], "no_repository", "{no_origin}");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, work_a.join("escape")).unwrap();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut list_paths = vec![out_cwd.clone()];
    #[cfg(unix)]
    list_paths.push(work_a.join("escape").to_string_lossy().into_owned());
    for (index, cwd) in list_paths.into_iter().enumerate() {
        let id = format!("out-list-{index}");
        send_json(&mut ws, json!({"type":"pull_request_list","reqId":id,"clientRequestId":id,"cwd":cwd,"state":"all","involvement":"all","limit":20})).await;
        let result = recv_until(&mut ws, |v| v["reqId"] == id).await;
        assert_eq!(result["ok"], false, "{result}");
        assert_eq!(result["error"]["reason"], "not_allowed", "{result}");
    }
    run_git(&work_a, &["checkout", "-b", "feat/a"]);
    std::fs::write(work_a.join("a.txt"), "hello\n").unwrap();

    // 1. Unconfined cwd rejected on all 5 cwd-taking frames.
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "out-st",
            "clientRequestId": "out-st",
            "cwd": out_cwd,
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "out-st").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");

    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "out-act",
            "clientRequestId": "out-act",
            "cwd": out_cwd,
            "action": "commit",
            "commitMessage": "nope",
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "out-act").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");

    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "out-pg",
            "clientRequestId": "out-pg",
            "cwd": out_cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "out-pg").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");

    send_json(
        &mut ws,
        json!({
            "type": "forge_providers",
            "reqId": "out-fp",
            "clientRequestId": "out-fp",
            "cwd": out_cwd,
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "out-fp").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_pull_request",
            "subId": "out-sub",
            "cwd": out_cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["subId"] == "out-sub").await;
    assert_eq!(r["type"], "error", "{r}");
    assert_eq!(r["code"], "not_allowed");
    assert_eq!(host.forge().active_surface_count(), 0);

    // 2. Cross-thread poisoning refused: work_a with thread_b rejected before mutating or linking!
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "cross-act",
            "clientRequestId": "cross-act",
            "cwd": a_cwd,
            "action": "commit_push_pr",
            // An explicit PR title and body keep this test independent of whether the host
            // text generator is ready yet (provider probe timing).
            "prTitle": "Forge wiring test PR",
            "prBody": "Forge wiring test body.",
            "commitMessage": "cross",
            "threadId": thread_b,
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "cross-act").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");
    assert_eq!(pr_driver.created_calls.load(Ordering::SeqCst), 0);

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_pull_request",
            "subId": "cross-sub",
            "cwd": a_cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "threadId": thread_b,
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["subId"] == "cross-sub").await;
    assert_eq!(r["type"], "error", "{r}");
    assert_eq!(r["code"], "not_allowed");

    // 3. Unknown threadId rejected with thread_not_found.
    send_json(
        &mut ws,
        json!({
            "type": "thread_pull_request",
            "reqId": "missing-tpr",
            "clientRequestId": "missing-tpr",
            "threadId": "th-does-not-exist",
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "missing-tpr").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "thread_not_found");

    // 4. Archived thread rejected with not_allowed.
    send_json(
        &mut ws,
        json!({
            "type": "archive_thread",
            "reqId": "arch-a",
            "clientRequestId": "arch-a",
            "threadId": thread_a,
            "archived": true,
        }),
    )
    .await;
    let arch = recv_until(&mut ws, |v| v["reqId"] == "arch-a").await;
    assert_eq!(arch["ok"], true, "{arch}");

    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "arch-st",
            "clientRequestId": "arch-st",
            "cwd": a_cwd,
            "threadId": thread_a,
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "arch-st").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");

    send_json(
        &mut ws,
        json!({
            "type": "thread_pull_request",
            "reqId": "arch-tpr",
            "clientRequestId": "arch-tpr",
            "threadId": thread_a,
        }),
    )
    .await;
    let r = recv_until(&mut ws, |v| v["reqId"] == "arch-tpr").await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["reason"], "not_allowed");

    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
// Copy in a child so a concurrent fork cannot inherit a writable handle to the executable.
fn write_test_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let source = path.with_extension("src");
    std::fs::write(&source, body).unwrap();
    let status = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn shell_quote_test_path(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(unix)]
#[tokio::test]
async fn p0_2_and_p1_7_gh_cli_env_allowlist_redacted_errors_and_rfc3339() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake-gh.sh");
    let fail_marker = dir.path().join("fail-auth");
    // Script verifies ambient host secrets are NOT forwarded, required flags ARE set, and
    // emits a secret-bearing stderr on auth failure to prove raw stderr is never echoed.
    let body = format!(
        r#"#!/bin/sh
if [ -n "${{GOAT2_HOST_TOKEN:-}}" ] || [ -n "${{GH_TOKEN:-}}" ] || [ -n "${{OPENAI_API_KEY:-}}" ]; then
  echo "env leak detected" >&2
  exit 99
fi
if [ "${{GH_PROMPT_DISABLED:-}}" != "1" ] || [ "${{NO_COLOR:-}}" != "1" ]; then
  echo "missing non-interactive flags" >&2
  exit 98
fi
if [ -f "{fail}" ]; then
  echo "not logged into any GitHub hosts; debug=ghp_abcdefghijklmnopqrstuvwxyz1234567890" >&2
  exit 1
fi
case "$1 $2" in
  "auth status")
    echo "Logged in to github.com"
    exit 0
    ;;
  "pr list")
    echo '[{{"number":77,"title":"Test PR","url":"https://github.com/owner/repo/pull/77","state":"OPEN","headRefName":"feat/gh","baseRefName":"main","isDraft":false,"updatedAt":"2026-12-01T12:00:00Z"}}]'
    exit 0
    ;;
  "pr create")
    echo "https://github.com/owner/repo/pull/77"
    exit 0
    ;;
  *)
    echo "unexpected args" >&2
    exit 2
    ;;
esac
"#,
        fail = fail_marker.display()
    );
    write_test_script(&script, &body);

    // 1. Missing binary -> Unavailable.
    let missing = GhCliPrDriver::new(dir.path().join("does-not-exist-gh"));
    let err = missing.check_ready(dir.path()).await.unwrap_err();
    assert!(matches!(err, GitActionError::Unavailable(_)), "{err:?}");

    // 2. Working script -> check_ready ok, find_open_pr returns RFC 3339 syncedAt!
    let driver = GhCliPrDriver::new(&script);
    driver.check_ready(dir.path()).await.unwrap();
    let pr = driver
        .find_open_pr(dir.path(), "feat/gh")
        .await
        .unwrap()
        .expect("pr returned");
    assert_eq!(pr.number.get(), 77);
    assert!(
        chrono::DateTime::parse_from_rfc3339(&pr.synced_at).is_ok(),
        "synced_at must be valid RFC 3339, got: {}",
        pr.synced_at
    );

    // 3. Auth failure with secret in stderr -> Precondition, NEVER echoes raw stderr/secret!
    std::fs::write(&fail_marker, "1").unwrap();
    let err = driver.check_ready(dir.path()).await.unwrap_err();
    match err {
        GitActionError::Precondition(msg) => {
            assert!(!msg.contains("ghp_"), "secret leaked: {msg}");
            assert!(!msg.contains("debug="), "raw stderr leaked: {msg}");
        }
        other => panic!("expected Precondition, got {other:?}"),
    }
}

#[tokio::test]
async fn p0_3_selective_staging_index_isolation_subdirs_and_literal_pathspecs() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;
    let _thread = start_thread(&host, &work).await;

    // Pre-stage pre_staged.txt in the index; also create selected.txt, other.txt, and sub/.
    let sub = work.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(work.join("pre_staged.txt"), "pre\n").unwrap();
    run_git(&work, &["add", "pre_staged.txt"]);
    std::fs::write(work.join("selected.txt"), "sel\n").unwrap();
    std::fs::write(work.join("other.txt"), "other\n").unwrap();

    // 1. Run selective commit from subdirectory `work/sub` with repo-relative `selected.txt`.
    // Must commit ONLY `selected.txt`, NOT `pre_staged.txt`!
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "sub-sel",
            "clientRequestId": "sub-sel",
            "cwd": sub.to_string_lossy(),
            "action": "commit",
            "commitMessage": "feat: selective from subdir",
            "filePaths": ["selected.txt"],
        }),
    )
    .await;
    let res = recv_command_result(&mut ws, "sub-sel").await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["value"]["gitAction"]["commit"]["status"], "created");
    let committed = run_git(&work, &["show", "--name-only", "--pretty=format:", "HEAD"]);
    assert_eq!(committed.trim(), "selected.txt");
    // pre_staged.txt and other.txt must still be untracked/uncommitted.
    let status = run_git(&work, &["status", "--porcelain"]);
    assert!(status.contains("pre_staged.txt"), "{status}");
    assert!(status.contains("other.txt"), "{status}");

    // 2. Pathspec magic (`:(glob)*.txt` or `*.txt`) must NEVER match `other.txt`!
    let head_before = run_git(&work, &["rev-parse", "HEAD"]);
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "magic",
            "clientRequestId": "magic",
            "cwd": work.to_string_lossy(),
            "action": "commit",
            "commitMessage": "bad glob",
            "filePaths": [":(glob)*.txt"],
        }),
    )
    .await;
    let res = recv_until(&mut ws, |v| v["reqId"] == "magic").await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(run_git(&work, &["rev-parse", "HEAD"]), head_before);

    // 3. Selective commit refused during merge (MERGE_HEAD present).
    let git_dir = run_git(&work, &["rev-parse", "--git-dir"]);
    let merge_head = work.join(&git_dir).join("MERGE_HEAD");
    std::fs::write(&merge_head, format!("{head_before}\n")).unwrap();
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "cwdOnlyIntent": "project",
            "reqId": "merge-sel",
            "clientRequestId": "merge-sel",
            "cwd": work.to_string_lossy(),
            "action": "commit",
            "commitMessage": "blocked during merge",
            "filePaths": ["other.txt"],
        }),
    )
    .await;
    let res = recv_until(&mut ws, |v| v["reqId"] == "merge-sel").await;
    std::fs::remove_file(&merge_head).unwrap();
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["code"], "failed_precondition");

    host.shutdown().await;
    server.abort();
}

struct MockScopedBackend {
    calls: AtomicUsize,
    involvements: Mutex<Vec<goat2_contracts::PullRequestInvolvement>>,
    detail: Mutex<ProtoDetail>,
    expected_token: String,
}

#[tokio::test]
async fn github_publish_discovery_works_without_a_forge_credential() {
    let data = tempfile::tempdir().unwrap();
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "unused".into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            pr_driver: Some(MockPrDriver::new()),
            ..Default::default()
        }),
    )
    .await;
    send_json(
        &mut ws,
        json!({"type":"forge_providers", "reqId":"cli", "clientRequestId":"cli"}),
    )
    .await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "cli").await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"]["forgeProviders"][0]["publishAuth"]["account"],
        "owner"
    );
    assert_eq!(
        reply["value"]["forgeProviders"][0]["publishAuth"]["status"],
        "authenticated"
    );
    assert!(
        reply["value"]["forgeProviders"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("no forge credential")
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn cross_repository_search_is_cached_per_credential_and_refreshable() {
    let (_root, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(data.path().join("forge-credentials")).unwrap();
    store
        .create(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("octocat".into()),
                secret_kind: None,
            },
            CredentialMaterial::Value(SecretValue::new("scoped-search-token".to_owned())),
        )
        .unwrap();
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "scoped-search-token".into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            pr_driver: Some(MockPrDriver::new()),
            ..Default::default()
        }),
    )
    .await;
    let _thread = start_thread(&host, &work).await;
    let frame = |id: &str, refresh: bool| {
        let mut frame = json!({"type":"pull_request_search","reqId":id,"clientRequestId":id,"cwd":work.to_string_lossy(),"relation":"review-requested","state":"open","organizations":["acme"],"limit":20});
        if refresh {
            frame["refresh"] = json!(true);
        }
        frame
    };
    send_json(&mut ws, frame("search-1", false)).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "search-1").await;
    assert_eq!(reply["ok"], true, "{reply}");
    let page = &reply["value"]["pullRequestSearch"];
    assert_eq!(page["host"], "github.com");
    assert_eq!(page["items"][0]["repository"], "elsewhere/lib");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    // The same search within the cache window is answered without a second forge read.
    send_json(&mut ws, frame("search-2", false)).await;
    let cached = recv_until(&mut ws, |v| v["reqId"] == "search-2").await;
    assert_eq!(cached["value"]["pullRequestSearch"], *page, "{cached}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    send_json(&mut ws, frame("search-3", true)).await;
    let refreshed = recv_until(&mut ws, |v| v["reqId"] == "search-3").await;
    assert_eq!(refreshed["ok"], true, "{refreshed}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    // A search with no viewer relation and no repository or organization is refused at the wire.
    send_json(&mut ws, json!({"type":"pull_request_search","reqId":"unbounded","clientRequestId":"unbounded","cwd":work.to_string_lossy(),"relation":"all","state":"open","limit":20})).await;
    let refused = recv_until(&mut ws, |v| v["reqId"] == "unbounded").await;
    assert_ne!(refused["ok"], true, "{refused}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn repository_list_uses_origin_without_project_identity() {
    let (_root, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:owner/repo.git",
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(data.path().join("forge-credentials")).unwrap();
    store
        .create(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("octocat".into()),
                secret_kind: None,
            },
            CredentialMaterial::Value(SecretValue::new("scoped-test-token-value".to_owned())),
        )
        .unwrap();
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "scoped-test-token-value".into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            pr_driver: Some(MockPrDriver::new()),
            credential_source: None,
            gitea_credentials: None,
            cli_credentials: None,
            github_app: None,
            gh_program: None,
            azure_credentials: None,
            text_generator: None,
            poll: ForgePollCadence::default(),
            git: Default::default(),
        }),
    )
    .await;
    let _thread = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"list","clientRequestId":"list","cwd":work.to_string_lossy(),"state":"all","involvement":"all","limit":20})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "list").await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        reply["value"]["pullRequestList"]["repository"],
        "owner/repo"
    );
    assert_eq!(reply["value"]["pullRequestList"]["scopeId"], "scope");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"list-refresh","clientRequestId":"list-refresh","cwd":work.to_string_lossy(),"state":"all","involvement":"all","limit":20,"refresh":true})).await;
    let refreshed = recv_until(&mut ws, |v| v["reqId"] == "list-refresh").await;
    assert_eq!(refreshed["ok"], true, "{refreshed}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    for (index, remote) in [
        "https://github.com/Owner/Repo.GIT",
        "ssh://git@github.com/Owner/Repo.git",
    ]
    .into_iter()
    .enumerate()
    {
        run_git(&work, &["remote", "set-url", "origin", remote]);
        let id = format!("list-origin-{index}");
        send_json(&mut ws, json!({"type":"pull_request_list","reqId":id,"clientRequestId":id,"cwd":work.to_string_lossy(),"state":"all","involvement":"all","limit":20})).await;
        let result = recv_until(&mut ws, |v| v["reqId"] == id).await;
        assert_eq!(
            result["value"]["pullRequestList"]["repository"], "owner/repo",
            "{result}"
        );
    }
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"filtered","clientRequestId":"filtered","cwd":work.to_string_lossy(),"state":"all","involvement":"all","limit":20,"author":"alice","draft":false,"review":"approved","checks":"passing","labels":["bug","needs review"]})).await;
    let filtered = recv_until(&mut ws, |v| v["reqId"] == "filtered").await;
    assert_eq!(filtered["ok"], true, "{filtered}");
    assert_eq!(
        filtered["value"]["pullRequestList"]["serverFilteredFields"],
        json!(["review", "checks", "labels"])
    );
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"pending","clientRequestId":"pending","cwd":work.to_string_lossy(),"state":"all","involvement":"all","limit":20,"author":"alice","checks":"pending"})).await;
    let pending = recv_until(&mut ws, |v| v["reqId"] == "pending").await;
    assert_eq!(pending["ok"], true, "{pending}");
    for involvement in ["assigned", "mentions"] {
        let before = backend.calls.load(Ordering::SeqCst);
        let id = if involvement == "assigned" {
            "involvement-regression"
        } else {
            involvement
        };
        send_json(&mut ws, json!({"type":"pull_request_list","reqId":id,"clientRequestId":id,"cwd":work.to_string_lossy(),"state":"all","involvement":involvement,"limit":20})).await;
        let result = recv_until(&mut ws, |v| v["reqId"] == id).await;
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(backend.calls.load(Ordering::SeqCst), before + 1);
        let expected = if involvement == "assigned" {
            goat2_contracts::PullRequestInvolvement::Assigned
        } else {
            goat2_contracts::PullRequestInvolvement::Mentions
        };
        assert_eq!(backend.involvements.lock().unwrap().last(), Some(&expected));
    }
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn repository_list_reports_git_spawn_failure_as_transport() {
    let (_root, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend)),
            pr_driver: Some(MockPrDriver::new()),
            credential_source: None,
            gitea_credentials: None,
            cli_credentials: None,
            github_app: None,
            gh_program: None,
            azure_credentials: None,
            text_generator: None,
            poll: ForgePollCadence::default(),
            git: goat2_host::worktree::git::Git::new("/nonexistent/pr-wp1-git"),
        }),
    )
    .await;
    let _thread = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"git-error","clientRequestId":"git-error","cwd":work.to_string_lossy(),"state":"all","involvement":"all","limit":20})).await;
    let result = recv_until(&mut ws, |v| v["reqId"] == "git-error").await;
    assert_eq!(result["error"]["reason"], "internal", "{result}");
    host.shutdown().await;
    server.abort();
}

impl ScopedForgeBackend for MockScopedBackend {
    fn dispatch_search(
        &self,
        request: &goat2_host::forge::PullRequestSearchRef,
        context: &ExecutionContext,
        _identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(context.operation, ForgeOperation::PullRequestSearch);
        assert_eq!(
            value.map(SecretValue::expose),
            Some(self.expected_token.as_str())
        );
        let mut summary = self.detail.lock().unwrap().summary.clone();
        summary.repository = "elsewhere/lib".into();
        summary.url = format!("https://github.com/elsewhere/lib/pull/{}", summary.number);
        let result = goat2_contracts::PullRequestSearchResult {
            scope_id: "search-scope".into(),
            host: request.host.clone(),
            query: format!("is:pr {:?}", request.relation),
            items: vec![summary],
            truncated: false,
            unresolved: None,
            next_cursor: None,
        };
        Ok(Box::pin(async move {
            fence.run(|| ()).unwrap();
            Ok(ForgeRead::Search(Box::new(result)))
        }))
    }
    fn dispatch_list(
        &self,
        request: &goat2_host::forge::PullRequestListRef,
        context: &ExecutionContext,
        _identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.involvements.lock().unwrap().push(request.involvement);
        if request.author.is_some() {
            assert_eq!(request.author.as_deref(), Some("alice"));
            if request.draft.is_some() {
                assert_eq!(request.draft, Some(false));
                assert_eq!(request.review.as_deref(), Some("approved"));
                assert_eq!(request.checks.as_deref(), Some("passing"));
                assert_eq!(
                    request.labels.as_deref(),
                    Some(["bug".to_owned(), "needs review".to_owned()].as_slice())
                );
            } else {
                assert_eq!(request.checks.as_deref(), Some("pending"));
            }
        }
        assert_eq!(context.operation, ForgeOperation::PullRequestList);
        assert_eq!(
            value.map(SecretValue::expose),
            Some(self.expected_token.as_str())
        );
        let result = goat2_contracts::PullRequestListResult {
            scope_id: "scope".into(),
            host: request.host.clone(),
            repository: request.repository.clone(),
            items: vec![],
            truncated: false,
            continues: false,
            server_filtered_fields: {
                let fields: Vec<String> = [
                    request.review.as_ref().map(|_| "review"),
                    request.checks.as_ref().map(|_| "checks"),
                    request.labels.as_ref().map(|_| "labels"),
                ]
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect();
                (!fields.is_empty()).then_some(fields)
            },
            next_cursor: None,
        };
        Ok(Box::pin(async move {
            fence.run(|| ()).unwrap();
            Ok(ForgeRead::List(result))
        }))
    }
    fn dispatch(
        &self,
        _request: &PullRequestRef,
        context: &ExecutionContext,
        _identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        assert_eq!(context.execution, "local");
        assert_eq!(value.expose(), self.expected_token);
        self.calls.fetch_add(1, Ordering::SeqCst);
        let summary = self.detail.lock().unwrap().summary.clone();
        Ok(Box::pin(async move { Ok(summary) }))
    }

    fn dispatch_operation(
        &self,
        _request: &PullRequestRef,
        context: &ExecutionContext,
        _identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        assert_eq!(context.execution, "local");
        assert_eq!(
            value.map(SecretValue::expose),
            Some(self.expected_token.as_str())
        );
        self.calls.fetch_add(1, Ordering::SeqCst);
        let detail = self.detail.lock().unwrap().clone();
        let op = context.operation;
        Ok(Box::pin(async move {
            match op {
                ForgeOperation::PullRequestSummary => Ok(ForgeRead::Summary(detail.summary)),
                ForgeOperation::PullRequestDetail => Ok(ForgeRead::Detail(detail)),
                ForgeOperation::PullRequestActivity
                | ForgeOperation::IssueGet
                | ForgeOperation::IssueComments
                | ForgeOperation::IssueSearch
                | ForgeOperation::RepositoryParent
                | ForgeOperation::PullRequestCheckoutInfo
                | ForgeOperation::PullRequestTimeline
                | ForgeOperation::PullRequestViewedFiles
                | ForgeOperation::PullRequestCheckLog
                | ForgeOperation::PullRequestWorkflowRuns
                | ForgeOperation::PullRequestDeployments
                | ForgeOperation::PullRequestDiff
                | ForgeOperation::PullRequestDiffFileContents => {
                    Err(Box::new(goat2_host::forge::ForgeError::Unavailable) as ForgeBackendError)
                }
                ForgeOperation::PullRequestList | ForgeOperation::PullRequestSearch => {
                    Err(Box::new(goat2_host::forge::ForgeError::Unavailable) as ForgeBackendError)
                }
                ForgeOperation::ProviderStatus => {
                    Ok(ForgeRead::Providers(vec![ProtoProviderStatus {
                        kind: "github".into(),
                        label: "GitHub".into(),
                        executable: Some("gh".into()),
                        status: "available".into(),
                        version: Some("2.65.0".into()),
                        install_hint: "Install gh".into(),
                        detail: None,
                        token_diagnostics: None,
                        auth: ProtoProviderAuth {
                            status: "authenticated".into(),
                            account: Some("octocat".into()),
                            host: Some("github.com".into()),
                            detail: None,
                            accounts: None,
                        },
                    }]))
                }
            }
        }))
    }
}

#[tokio::test]
async fn p1_4_scoped_forge_service_end_to_end_without_panic() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    // Seed a real CredentialStore token for https://github.com before opening ForgeHost.
    let store = CredentialStore::open(data.path().join("forge-credentials")).unwrap();
    store
        .create(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("octocat".into()),
                secret_kind: None,
            },
            CredentialMaterial::Value(SecretValue::new("scoped-test-token-value".to_owned())),
        )
        .unwrap();

    let scoped_backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "scoped-test-token-value".into(),
    });
    let pr_driver = MockPrDriver::new();

    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(scoped_backend.clone())),
            pr_driver: Some(pr_driver.clone()),
            credential_source: None,
            gitea_credentials: None,
            cli_credentials: None,
            github_app: None,
            gh_program: None,
            azure_credentials: None,
            text_generator: None,
            poll: ForgePollCadence {
                open_interval: Duration::from_secs(600),
                checks_pending_interval: Duration::from_secs(600),
                merged_interval: Duration::from_secs(600),
            },
            git: Default::default(),
        }),
    )
    .await;

    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // 1. forge_providers through scoped backend.
    send_json(
        &mut ws,
        json!({
            "type": "forge_providers",
            "reqId": "sc-fp",
            "clientRequestId": "sc-fp",
        }),
    )
    .await;
    let fp = recv_until(&mut ws, |v| v["reqId"] == "sc-fp").await;
    assert_eq!(fp["ok"], true, "{fp}");
    assert_eq!(fp["value"]["forgeProviders"][0]["kind"], "github");

    // 2. pull_request_get (cached + refresh) through scoped backend.
    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "sc-pg1",
            "clientRequestId": "sc-pg1",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "includeDetail": true,
            "refresh": false,
        }),
    )
    .await;
    let pg1 = recv_until(&mut ws, |v| v["reqId"] == "sc-pg1").await;
    assert_eq!(pg1["ok"], true, "{pg1}");
    assert_eq!(pg1["value"]["pullRequestDetail"]["headSha"], "deadbeef");

    send_json(
        &mut ws,
        json!({
            "type": "pull_request_get",
            "reqId": "sc-pg2",
            "clientRequestId": "sc-pg2",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "includeDetail": true,
            "refresh": true,
        }),
    )
    .await;
    let pg2 = recv_until(&mut ws, |v| v["reqId"] == "sc-pg2").await;
    assert_eq!(pg2["ok"], true, "{pg2}");

    // 3. subscribe_pull_request + unsubscribe through scoped backend (no panic!).
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_pull_request",
            "subId": "sc-sub",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "threadId": thread_id,
        }),
    )
    .await;
    let ev = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_changed" && v["subId"] == "sc-sub"
    })
    .await;
    assert_eq!(ev["detail"]["summary"]["number"], 42);
    assert_eq!(host.forge().active_surface_count(), 1);

    send_json(&mut ws, json!({ "type": "unsubscribe", "subId": "sc-sub" })).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while host.forge().active_surface_count() != 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    }
    assert!(scoped_backend.calls.load(Ordering::SeqCst) >= 3);

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn p1_5_host_status_forge_switch_and_preflight_readiness() {
    // Part A: host WITHOUT forge service omits `forge` on `host_status`.
    let data_off = tempfile::tempdir().unwrap();
    let (host_off, mut ws_off, server_off) =
        start_ws_host_with_config(data_off.path(), Some(ForgeHostConfig::default())).await;
    send_json(
        &mut ws_off,
        json!({ "type": "subscribe_host_status", "subId": "hs-off" }),
    )
    .await;
    let hs_off = recv_until(&mut ws_off, |v| {
        v["type"] == "host_status" && v["subId"] == "hs-off"
    })
    .await;
    assert!(
        hs_off.get("forge").is_none(),
        "forge flag should be omitted when unconfigured: {hs_off}"
    );
    assert!(hs_off.get("pullRequestMethods").is_none(), "{hs_off}");
    let off_workspace = tempfile::tempdir().unwrap();
    let _off_thread = start_thread(&host_off, off_workspace.path()).await;
    send_json(&mut ws_off, json!({"type":"pull_request_list","reqId":"off-list","clientRequestId":"off-list","cwd":off_workspace.path(),"host":"github.com","repository":"owner/repo","state":"all","involvement":"all","limit":20})).await;
    let off_list = recv_until(&mut ws_off, |v| v["reqId"] == "off-list").await;
    assert_eq!(off_list["error"]["reason"], "forge_disabled", "{off_list}");
    for (kind, input) in [
        ("pull_request_assignee_candidates", json!({"query":"alice"})),
        ("pull_request_milestone_candidates", json!({})),
        ("pull_request_set_milestone", json!({"milestone":null})),
        (
            "pull_request_set_assignees",
            json!({"assignees":["alice"],"assigned":true}),
        ),
    ] {
        send_json(&mut ws_off, json!({"type":kind,"reqId":kind,"clientRequestId":kind,"cwd":off_workspace.path(),"pullRequest":{"host":"github.com","repository":"owner/repo","number":42},"input":input})).await;
        let response = recv_until(&mut ws_off, |v| v["reqId"] == kind).await;
        assert_eq!(response["error"]["reason"], "forge_disabled", "{response}");
    }
    send_json(&mut ws_off, json!({"type":"git_prepare_pull_request_thread", "reqId":"off-checkout", "clientRequestId":"off-checkout", "cwd":off_workspace.path(), "reference":{"host":"github.com","repository":"owner/repo","number":42}, "mode":"local"})).await;
    let off_checkout = recv_until(&mut ws_off, |v| v["reqId"] == "off-checkout").await;
    assert_eq!(
        off_checkout["error"]["reason"], "forge_disabled",
        "{off_checkout}"
    );
    host_off.shutdown().await;
    server_off.abort();

    // Part B: host WITH forge service emits `forge: true`, and refuses unauthenticated
    // `commit_push_pr` BEFORE creating branch/commit/push (passing refusal -> retryable!).
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let pr_driver = MockPrDriver::new();
    *pr_driver.ready_error.lock().unwrap() = Some(GitActionError::Precondition(
        "Forge provider is not authenticated.".into(),
    ));
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    send_json(
        &mut ws,
        json!({ "type": "subscribe_host_status", "subId": "hs-on" }),
    )
    .await;
    let hs_on = recv_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs-on"
    })
    .await;
    assert_eq!(hs_on["forge"], true, "{hs_on}");
    for method in [
        "git_create_pr_templates",
        "git_prepare_pull_request_thread",
        "pull_request_capabilities",
        "pull_request_run_action",
        "pull_request_update",
        "pull_request_comment",
        "pull_request_update_comment",
        "pull_request_submit_review",
        "pull_request_reply_thread",
        "pull_request_set_thread_resolution",
        "pull_request_set_reaction",
        "pull_request_reviewer_candidates",
        "pull_request_request_reviewers",
        "pull_request_label_candidates",
        "pull_request_base_candidates",
        "pull_request_set_labels",
        "pull_request_assignee_candidates",
        "pull_request_set_assignees",
        "pull_request_milestone_candidates",
        "pull_request_set_milestone",
        "issue_get",
        "pull_request_timeline",
        "pull_request_viewed_files",
        "pull_request_diff",
        "pull_request_diff_file_contents",
        "pull_request_diff_merge_proof",
        "pull_request_linked_threads",
        "pull_request_list_filters",
        "pull_request_list_advanced_filters_v2",
        "pull_request_list_involvement",
    ] {
        assert!(
            hs_on["pullRequestMethods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|value| value == method)),
            "{hs_on}"
        );
    }
    assert_eq!(hs_on["gitPull"], true, "{hs_on}");

    std::fs::write(work.join("dirty.txt"), "change\n").unwrap();
    let head_before = run_git(&work, &["rev-parse", "HEAD"]);
    let frame = json!({
        "type": "git_run_action",
        "reqId": "unauth-1",
        "clientRequestId": "retryable-pr-key",
        "cwd": cwd,
        "action": "commit_push_pr",
        // An explicit PR title and body keep this test independent of whether the host
        // text generator is ready yet (provider probe timing).
        "prTitle": "Forge wiring test PR",
        "prBody": "Forge wiring test body.",
        "commitMessage": "feat: gated on auth",
        "featureBranch": true,
        "branchName": "feat/unauth",
        "threadId": thread_id,
    });
    send_json(&mut ws, frame.clone()).await;
    let fail = recv_until(&mut ws, |v| v["reqId"] == "unauth-1").await;
    assert_eq!(fail["ok"], false, "{fail}");
    assert_eq!(fail["error"]["code"], "failed_precondition");
    assert!(fail["error"].get("details").is_none());
    // Zero repo mutation occurred!
    assert_eq!(
        run_git(&work, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
    assert_eq!(run_git(&work, &["rev-parse", "HEAD"]), head_before);
    assert!(run_git(&work, &["branch", "--list", "feat/unauth"]).is_empty());

    // After authenticating, retrying the EXACT SAME clientRequestId succeeds (passing refusal)!
    *pr_driver.ready_error.lock().unwrap() = None;
    let mut retry = frame;
    retry["reqId"] = json!("unauth-2");
    send_json(&mut ws, retry).await;
    let ok = recv_command_result(&mut ws, "unauth-2").await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["value"]["gitAction"]["branch"]["status"], "created");
    assert_eq!(ok["value"]["gitAction"]["commit"]["status"], "created");
    assert_eq!(ok["value"]["gitAction"]["push"]["status"], "pushed");
    assert_eq!(ok["value"]["gitAction"]["pr"]["status"], "created");

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn p1_6_base_head_guard_and_partial_failure_details_and_invalidation() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Pending, "pending"));
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // 1. On `main` (head == base), `commit_push_pr` without `featureBranch` is refused BEFORE
    // committing or pushing.
    std::fs::write(work.join("on-main.txt"), "nope\n").unwrap();
    let main_head = run_git(&work, &["rev-parse", "HEAD"]);
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "base-eq-head",
            "clientRequestId": "base-eq-head",
            "cwd": cwd,
            "action": "commit_push_pr",
            // An explicit PR title and body keep this test independent of whether the host
            // text generator is ready yet (provider probe timing).
            "prTitle": "Forge wiring test PR",
            "prBody": "Forge wiring test body.",
            "commitMessage": "should not commit on main",
            "prBaseBranch": "main",
            "threadId": thread_id,
        }),
    )
    .await;
    let refused = recv_until(&mut ws, |v| v["reqId"] == "base-eq-head").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "failed_precondition");
    assert_eq!(run_git(&work, &["rev-parse", "HEAD"]), main_head);
    std::fs::remove_file(work.join("on-main.txt")).unwrap();

    // 2. Create & link PR #42 on `feat/s12`, open a `subscribe_pull_request` surface.
    run_git(&work, &["checkout", "-b", "feat/s12"]);
    std::fs::write(work.join("step1.txt"), "v1\n").unwrap();
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "init-pr",
            "clientRequestId": "init-pr",
            "cwd": cwd,
            "action": "commit_push_pr",
            // An explicit PR title and body keep this test independent of whether the host
            // text generator is ready yet (provider probe timing).
            "prTitle": "Forge wiring test PR",
            "prBody": "Forge wiring test body.",
            "commitMessage": "feat: initial",
            "threadId": thread_id,
        }),
    )
    .await;
    let init = recv_command_result(&mut ws, "init-pr").await;
    assert_eq!(init["ok"], true, "{init}");

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_pull_request",
            "subId": "partial-sub",
            "cwd": cwd,
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
            "threadId": thread_id,
        }),
    )
    .await;
    let first = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_changed" && v["subId"] == "partial-sub"
    })
    .await;
    assert_eq!(first["detail"]["summary"]["checksState"], "pending");

    // 3. Simulate partial failure: push succeeds, then `create_pr` fails!
    // Clear existing PR in driver so it attempts `create_pr` after pushing, set create_error,
    // and update backend checks to `passing` to verify push invalidation STILL fires.
    *pr_driver.existing.lock().unwrap() = None;
    *pr_driver.create_error.lock().unwrap() = Some(GitActionError::ForgeFailed(
        "Forge rate limit reached.".into(),
    ));
    backend.set_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    std::fs::write(work.join("step2.txt"), "v2\n").unwrap();

    let partial_frame = json!({
        "type": "git_run_action",
        "reqId": "partial-1",
        "clientRequestId": "partial-key",
        "cwd": cwd,
        "action": "commit_push_pr",
        // An explicit PR title and body keep this test independent of whether the host
        // text generator is ready yet (provider probe timing).
        "prTitle": "Forge wiring test PR",
        "prBody": "Forge wiring test body.",
        "commitMessage": "feat: step 2",
        "threadId": thread_id,
    });
    send_json(&mut ws, partial_frame.clone()).await;
    let failed = recv_command_result(&mut ws, "partial-1").await;
    assert_eq!(failed["ok"], false, "{failed}");
    let completed = &failed["error"]["details"]["completed"];
    assert_eq!(completed["commit"]["status"], "created", "{failed}");
    assert_eq!(completed["push"]["status"], "pushed", "{failed}");
    assert_eq!(completed["pr"]["status"], "failed", "{failed}");

    // Open PR subscription MUST still receive the invalidated refresh despite later PR error!
    let refreshed = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_changed"
            && v["subId"] == "partial-sub"
            && v["detail"]["summary"]["checksState"] == "passing"
    })
    .await;
    assert_eq!(refreshed["detail"]["checks"][0]["status"], "success");

    // Replaying the same clientRequestId after a mutating failure returns the cached error
    // (NOT passing — does NOT create another commit or invoke create_pr again!).
    let calls_before = pr_driver.created_calls.load(Ordering::SeqCst);
    let mut replay = partial_frame;
    replay["reqId"] = json!("partial-replay");
    send_json(&mut ws, replay).await;
    let replayed = recv_until(&mut ws, |v| v["reqId"] == "partial-replay").await;
    assert_eq!(replayed["ok"], false, "{replayed}");
    assert_eq!(
        replayed["error"]["details"]["completed"]["push"]["status"],
        "pushed"
    );
    assert_eq!(pr_driver.created_calls.load(Ordering::SeqCst), calls_before);

    host.shutdown().await;
    server.abort();
}

// =========================================================================
// Wave B-3: Wire-level Multi-PR & Git Branch Ops integration tests
// =========================================================================

struct PerPrMockBackend {
    details: Mutex<std::collections::HashMap<u32, ProtoDetail>>,
}

impl PerPrMockBackend {
    fn new(items: Vec<ProtoDetail>) -> Arc<Self> {
        let mut map = std::collections::HashMap::new();
        for item in items {
            map.insert(item.summary.number.get(), item);
        }
        Arc::new(Self {
            details: Mutex::new(map),
        })
    }
}

#[async_trait]
impl ForgeBackend for PerPrMockBackend {
    async fn read_pull_request(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        self.details
            .lock()
            .unwrap()
            .get(&request.number.get())
            .map(|d| d.summary.clone())
            .ok_or_else(|| Box::new(goat2_host::forge::ForgeError::NotFound) as ForgeBackendError)
    }

    async fn read_detail(
        &self,
        request: &PullRequestRef,
    ) -> Result<ProtoDetail, ForgeBackendError> {
        self.details
            .lock()
            .unwrap()
            .get(&request.number.get())
            .cloned()
            .ok_or_else(|| Box::new(goat2_host::forge::ForgeError::NotFound) as ForgeBackendError)
    }

    async fn read_providers(
        &self,
        _request: &PullRequestRef,
    ) -> Result<Vec<ProtoProviderStatus>, ForgeBackendError> {
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn wave_b3_multi_pr_thread_pull_request_and_git_status_over_ws() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    // Check out the PR branch before the host starts. The forge service turns on the PR sync
    // reactor, which reads this worktree's git status in the background (thread start, the
    // discovery invalidation of the refresh below). A plain git_status request shares a scan
    // already in flight, so a checkout made while one runs can come back as the old branch.
    run_git(&work, &["checkout", "-b", "feat/pr-101"]);
    let data = tempfile::tempdir().unwrap();

    let mut d1 = sample_detail(PullRequestChecksState::Passing, "success");
    d1.summary.number = NonZeroU32::new(101).unwrap();
    d1.summary.url = "https://github.com/owner/repo/pull/101".into();
    d1.summary.head_branch = "feat/pr-101".into();
    d1.summary.title = "PR 101 Live".into();
    d1.head_sha = Some("sha101".into());

    let mut d2 = sample_detail(PullRequestChecksState::Pending, "pending");
    d2.summary.number = NonZeroU32::new(202).unwrap();
    d2.summary.url = "https://github.com/owner/repo/pull/202".into();
    d2.summary.head_branch = "feat/pr-202".into();
    d2.summary.title = "PR 202 Live".into();
    d2.head_sha = Some("sha202".into());

    let backend = PerPrMockBackend::new(vec![d1.clone(), d2.clone()]);
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend)),
            pr_driver: Some(pr_driver),
            credential_source: None,
            gitea_credentials: None,
            cli_credentials: None,
            github_app: None,
            gh_program: None,
            azure_credentials: None,
            text_generator: None,
            poll: ForgePollCadence::default(),
            git: Default::default(),
        }),
    )
    .await;

    let thread_id = start_thread(&host, &work).await;
    let tid = goat2_contracts::ThreadId::new(thread_id.clone());
    let cwd = work.to_string_lossy().into_owned();

    // Link two PRs on the same thread (different branches) with stale titles.
    let mut cached1 = d1.summary.clone();
    cached1.title = "PR 101 Cached".into();
    let mut cached2 = d2.summary.clone();
    cached2.title = "PR 202 Cached".into();
    host.forge()
        .link_thread_pr(tid.clone(), work.clone(), cached1);
    host.forge()
        .link_thread_pr(tid.clone(), work.clone(), cached2);

    // 1. thread_pull_request returns BOTH PRs refreshed in `pullRequests` and primary in `pullRequest`.
    send_json(
        &mut ws,
        json!({
            "type": "thread_pull_request",
            "reqId": "multi-tpr",
            "clientRequestId": "multi-tpr-key",
            "threadId": thread_id,
            "refresh": true,
        }),
    )
    .await;
    let tpr = recv_until(&mut ws, |v| v["reqId"] == "multi-tpr").await;
    assert_eq!(tpr["ok"], true, "{tpr}");
    let payload = &tpr["value"]["threadPullRequest"];
    assert_eq!(payload["pullRequest"]["number"], 202);
    assert_eq!(payload["detail"]["headSha"], "sha202");
    let list = payload["pullRequests"]
        .as_array()
        .expect("pullRequests array");
    assert_eq!(list.len(), 2);
    // Newest link first (#4813, thread_pr.rs): 202 was linked after 101.
    assert_eq!(list[0]["number"], 202);
    assert_eq!(list[0]["title"], "PR 202 Live");
    assert_eq!(list[1]["number"], 101);
    assert_eq!(list[1]["title"], "PR 101 Live");

    // 2. git_status matches the linked PR for the currently checked-out branch (`feat/pr-101`).
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "gs-101",
            "clientRequestId": "gs-101",
            "cwd": cwd,
            "threadId": thread_id,
            "includePr": true,
        }),
    )
    .await;
    let gs = recv_until(&mut ws, |v| v["reqId"] == "gs-101").await;
    assert_eq!(gs["ok"], true, "{gs}");
    assert_eq!(gs["value"]["gitStatus"]["pr"]["number"], 101, "{gs}");
    assert_eq!(
        gs["value"]["gitStatus"]["pr"]["title"], "PR 101 Live",
        "{gs}"
    );

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn wave_b3_git_branch_ops_over_ws_and_worktree_safety() {
    let (repo_dir, _bare, work) = init_repo_with_origin();
    let (_out_dir, _out_bare, outside) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let pr_driver = MockPrDriver::new();
    let (host, mut ws, server) =
        start_ws_host(data.path(), backend.clone(), pr_driver.clone()).await;

    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // 1. Workspace confinement enforced on branch ops.
    send_json(
        &mut ws,
        json!({
            "type": "git_create_branch",
            "cwdOnlyIntent": "project",
            "reqId": "unconfined-br",
            "clientRequestId": "unconfined-br",
            "cwd": outside.to_string_lossy(),
            "branch": "feat/nope",
        }),
    )
    .await;
    let confined = recv_until(&mut ws, |v| v["reqId"] == "unconfined-br").await;
    assert_eq!(confined["ok"], false, "{confined}");
    assert_eq!(confined["error"]["reason"], "not_allowed");

    // 2. git_create_branch (checkout defaults to true) + idempotency dedupe & conflict.
    let create_frame = json!({
        "type": "git_create_branch",
        "reqId": "br-create-1",
        "clientRequestId": "br-create-key",
        "cwd": cwd,
        "branch": "feat/ws-branch",
        "threadId": thread_id,
    });
    send_json(&mut ws, create_frame.clone()).await;
    let res = recv_until(&mut ws, |v| v["reqId"] == "br-create-1").await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["value"]["gitCreateBranch"]["branch"], "feat/ws-branch");
    assert_eq!(res["value"]["gitCreateBranch"]["checkedOut"], true);
    let created_sha = res["value"]["gitCreateBranch"]["commitSha"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        run_git(&work, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feat/ws-branch"
    );

    // Dedupe replay returns cached result without failing with "already exists".
    let mut replay = create_frame;
    replay["reqId"] = json!("br-create-replay");
    send_json(&mut ws, replay).await;
    let rep = recv_until(&mut ws, |v| v["reqId"] == "br-create-replay").await;
    assert_eq!(rep["ok"], true, "{rep}");
    assert_eq!(rep["value"]["deduped"], true);
    assert_eq!(rep["value"]["gitCreateBranch"]["commitSha"], created_sha);

    // Same clientRequestId with different args -> idempotency_conflict.
    send_json(
        &mut ws,
        json!({
            "type": "git_create_branch",
            "reqId": "br-create-conflict",
            "clientRequestId": "br-create-key",
            "cwd": cwd,
            "branch": "feat/other",
            "threadId": thread_id,
        }),
    )
    .await;
    let conf = recv_until(&mut ws, |v| v["reqId"] == "br-create-conflict").await;
    assert_eq!(conf["ok"], false, "{conf}");
    assert_eq!(conf["error"]["reason"], "idempotency_conflict");

    // Create an unmerged commit on `feat/ws-branch`.
    std::fs::write(work.join("branch.txt"), "unmerged\n").unwrap();
    run_git(&work, &["add", "branch.txt"]);
    run_git(&work, &["commit", "-m", "branch work"]);

    // Push a remote-only branch to origin so we can test remote-tracking checkout over WS.
    run_git(&work, &["checkout", "-b", "feat/remote-ws", "main"]);
    std::fs::write(work.join("r.txt"), "remote\n").unwrap();
    run_git(&work, &["add", "r.txt"]);
    run_git(&work, &["commit", "-m", "remote commit"]);
    run_git(&work, &["push", "origin", "feat/remote-ws"]);
    run_git(&work, &["checkout", "main"]);
    run_git(&work, &["branch", "-D", "feat/remote-ws"]);

    // 3. git_checkout_branch on remote-tracking ref `origin/feat/remote-ws`.
    send_json(
        &mut ws,
        json!({
            "type": "git_checkout_branch",
            "reqId": "br-co-remote",
            "clientRequestId": "br-co-remote",
            "cwd": cwd,
            "branch": "origin/feat/remote-ws",
            "threadId": thread_id,
        }),
    )
    .await;
    let co_remote = recv_until(&mut ws, |v| v["reqId"] == "br-co-remote").await;
    assert_eq!(co_remote["ok"], true, "{co_remote}");
    assert_eq!(
        co_remote["value"]["gitCheckoutBranch"]["branch"],
        "feat/remote-ws"
    );
    assert_eq!(
        co_remote["value"]["gitCheckoutBranch"]["upstreamRef"],
        "origin/feat/remote-ws"
    );

    // 4. Create a linked worktree on `wt/locked-branch`, verify checkout & delete refuse cleanly.
    let linked_wt = repo_dir.path().join("ws-linked-wt");
    run_git(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "wt/locked-branch",
            linked_wt.to_str().unwrap(),
            "main",
        ],
    );
    send_json(
        &mut ws,
        json!({
            "type": "git_checkout_branch",
            "reqId": "br-co-wt",
            "clientRequestId": "br-co-wt",
            "cwd": cwd,
            "branch": "wt/locked-branch",
            "threadId": thread_id,
        }),
    )
    .await;
    let co_wt = recv_until(&mut ws, |v| v["reqId"] == "br-co-wt").await;
    assert_eq!(co_wt["ok"], false, "{co_wt}");
    assert_eq!(co_wt["error"]["code"], "failed_precondition");
    assert!(
        co_wt["error"]["message"]
            .as_str()
            .unwrap()
            .contains("worktree")
    );

    // 5. Switch back to `main`, verify delete rules over WS:
    //    - option-like `--flag` -> invalid_request
    //    - default branch `main` -> failed_precondition
    //    - unmerged `feat/ws-branch` with force: false -> failed_precondition
    //    - unmerged `feat/ws-branch` with force: true -> ok
    //    - deleting `feat/ws-branch` again -> not_found
    send_json(
        &mut ws,
        json!({
            "type": "git_checkout_branch",
            "reqId": "br-co-main",
            "clientRequestId": "br-co-main",
            "cwd": cwd,
            "branch": "main",
            "threadId": thread_id,
        }),
    )
    .await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "br-co-main").await["ok"],
        true
    );

    send_json(
        &mut ws,
        json!({
            "type": "git_delete_branch",
            "reqId": "br-del-flag",
            "clientRequestId": "br-del-flag",
            "cwd": cwd,
            "branch": "--force",
            "threadId": thread_id,
        }),
    )
    .await;
    let del_flag = recv_until(&mut ws, |v| v["reqId"] == "br-del-flag").await;
    assert_eq!(del_flag["ok"], false, "{del_flag}");
    assert_eq!(del_flag["error"]["code"], "invalid_request");

    send_json(
        &mut ws,
        json!({
            "type": "git_delete_branch",
            "reqId": "br-del-unmerged",
            "clientRequestId": "br-del-unmerged",
            "cwd": cwd,
            "branch": "feat/ws-branch",
            "force": false,
            "threadId": thread_id,
        }),
    )
    .await;
    let del_unmerged = recv_until(&mut ws, |v| v["reqId"] == "br-del-unmerged").await;
    assert_eq!(del_unmerged["ok"], false, "{del_unmerged}");
    assert_eq!(del_unmerged["error"]["code"], "failed_precondition");

    send_json(
        &mut ws,
        json!({
            "type": "git_delete_branch",
            "reqId": "br-del-force",
            "clientRequestId": "br-del-force",
            "cwd": cwd,
            "branch": "feat/ws-branch",
            "force": true,
            "threadId": thread_id,
        }),
    )
    .await;
    let del_force = recv_until(&mut ws, |v| v["reqId"] == "br-del-force").await;
    assert_eq!(del_force["ok"], true, "{del_force}");
    assert_eq!(
        del_force["value"]["gitDeleteBranch"]["branch"],
        "feat/ws-branch"
    );
    assert_eq!(del_force["value"]["gitDeleteBranch"]["forced"], true);

    send_json(
        &mut ws,
        json!({
            "type": "git_delete_branch",
            "reqId": "br-del-missing",
            "clientRequestId": "br-del-missing",
            "cwd": cwd,
            "branch": "feat/ws-branch",
            "force": true,
            "threadId": thread_id,
        }),
    )
    .await;
    let del_missing = recv_until(&mut ws, |v| v["reqId"] == "br-del-missing").await;
    assert_eq!(del_missing["ok"], false, "{del_missing}");
    assert_eq!(del_missing["error"]["code"], "not_found");

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn ws_link_and_unlink_thread_pull_request_roundtrip() {
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, _bare, work) = init_repo_with_origin();

    let mut detail_42 = sample_detail(PullRequestChecksState::Passing, "success");
    detail_42.summary.number = NonZeroU32::new(42).unwrap();
    detail_42.summary.title = "Enriched PR 42".into();

    struct MultiPrMockBackend {
        pr_42: ProtoDetail,
    }
    #[async_trait]
    impl ForgeBackend for MultiPrMockBackend {
        async fn read_pull_request(
            &self,
            request: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            if request.number.get() == 42 {
                Ok(self.pr_42.summary.clone())
            } else {
                Err(Box::new(goat2_host::forge::ForgeError::NotFound))
            }
        }
        async fn read_detail(
            &self,
            request: &PullRequestRef,
        ) -> Result<ProtoDetail, ForgeBackendError> {
            if request.number.get() == 42 {
                Ok(self.pr_42.clone())
            } else {
                Err(Box::new(goat2_host::forge::ForgeError::NotFound))
            }
        }
    }

    let backend = Arc::new(MultiPrMockBackend {
        pr_42: detail_42.clone(),
    });
    let forge_cfg = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        ..ForgeHostConfig::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(forge_cfg)).await;
    let thread_id = start_thread_keyed(&host, "link-pr-thread", &work).await;

    // 1. Link PR #42 (enriched via ForgeService.pull_request_get).
    send_json(
        &mut ws,
        json!({
            "type": "link_thread_pull_request",
            "reqId": "link-42",
            "clientRequestId": "link-42",
            "threadId": thread_id,
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42
            },
            "url": "https://github.com/owner/repo/pull/42"
        }),
    )
    .await;
    let res42 = recv_until(&mut ws, |v| v["reqId"] == "link-42").await;
    assert_eq!(res42["ok"], true, "{res42}");
    let prs_after_42 = res42["value"]["threadPullRequest"]["pullRequests"]
        .as_array()
        .expect("pullRequests array");
    assert_eq!(prs_after_42.len(), 1);
    assert_eq!(prs_after_42[0]["number"], 42);
    assert_eq!(prs_after_42[0]["title"], "Enriched PR 42");

    // 2. Link PR #77 (backend returns NotFound -> falls back cleanly to minimal summary with URL).
    send_json(
        &mut ws,
        json!({
            "type": "link_thread_pull_request",
            "reqId": "link-77",
            "clientRequestId": "link-77",
            "threadId": thread_id,
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 77
            },
            "url": "https://github.com/owner/repo/pull/77"
        }),
    )
    .await;
    let res77 = recv_until(&mut ws, |v| v["reqId"] == "link-77").await;
    assert_eq!(res77["ok"], true, "{res77}");
    let prs_after_77 = res77["value"]["threadPullRequest"]["pullRequests"]
        .as_array()
        .expect("pullRequests array with both PRs");
    assert_eq!(prs_after_77.len(), 2);
    // Newest link first (#4813, thread_pr.rs): 77 was linked after 42.
    assert_eq!(prs_after_77[0]["number"], 77);
    assert_eq!(prs_after_77[0]["title"], "#77");
    assert_eq!(
        prs_after_77[0]["url"],
        "https://github.com/owner/repo/pull/77"
    );
    assert_eq!(prs_after_77[1]["number"], 42);

    // 3. Unlink PR #42: PR #77 remains linked and becomes the primary pullRequest.
    send_json(
        &mut ws,
        json!({
            "type": "unlink_thread_pull_request",
            "reqId": "unlink-42",
            "clientRequestId": "unlink-42",
            "threadId": thread_id,
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42
            }
        }),
    )
    .await;
    let un42 = recv_until(&mut ws, |v| v["reqId"] == "unlink-42").await;
    assert_eq!(un42["ok"], true, "{un42}");
    let prs_after_un42 = un42["value"]["threadPullRequest"]["pullRequests"]
        .as_array()
        .expect("pullRequests still has PR #77");
    assert_eq!(prs_after_un42.len(), 1);
    assert_eq!(prs_after_un42[0]["number"], 77);
    assert_eq!(
        un42["value"]["threadPullRequest"]["pullRequest"]["number"],
        77
    );

    // 4. Unlink PR #77: thread now has no linked PRs.
    send_json(
        &mut ws,
        json!({
            "type": "unlink_thread_pull_request",
            "reqId": "unlink-77",
            "clientRequestId": "unlink-77",
            "threadId": thread_id,
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 77
            }
        }),
    )
    .await;
    let un77 = recv_until(&mut ws, |v| v["reqId"] == "unlink-77").await;
    assert_eq!(un77["ok"], true, "{un77}");
    assert!(un77["value"]["threadPullRequest"]["pullRequest"].is_null());
    assert!(un77["value"]["threadPullRequest"]["pullRequests"].is_null());

    // 5. Missing thread returns thread_not_found.
    send_json(
        &mut ws,
        json!({
            "type": "link_thread_pull_request",
            "reqId": "link-missing",
            "clientRequestId": "link-missing",
            "threadId": "thr-does-not-exist",
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 99
            }
        }),
    )
    .await;
    let missing = recv_until(&mut ws, |v| v["reqId"] == "link-missing").await;
    assert_eq!(missing["ok"], false, "{missing}");
    assert_eq!(missing["error"]["reason"], "thread_not_found");

    // 6. Unsafe / mismatched URLs are rejected both on the WS wire decoder and in-process command.
    for (idx, bad_url) in [
        "javascript:alert(1)",
        "https://evil.example/owner/repo/pull/42",
        "https://github.com/other/repo/pull/42",
        "https://github.com/owner/repo/pull/999",
    ]
    .iter()
    .enumerate()
    {
        let req_id = format!("link-bad-url-{idx}");
        send_json(
            &mut ws,
            json!({
                "type": "link_thread_pull_request",
                "reqId": req_id,
                "clientRequestId": req_id,
                "threadId": thread_id,
                "pullRequest": {
                    "host": "github.com",
                    "repository": "owner/repo",
                    "number": 42
                },
                "url": bad_url
            }),
        )
        .await;
        let err_frame = recv_until(&mut ws, |v| v["type"] == "error").await;
        assert_eq!(err_frame["code"], "bad_frame", "{err_frame}");

        let direct = host
            .command(ClientFrame::LinkThreadPullRequest {
                req_id: format!("direct-bad-{idx}"),
                client_request_id: format!("direct-bad-{idx}"),
                thread_id: goat2_contracts::ThreadId::new(&thread_id),
                pull_request: goat2_contracts::PullRequestRef {
                    host: "github.com".into(),
                    repository: "owner/repo".into(),
                    number: NonZeroU32::new(42).unwrap(),
                },
                url: Some((*bad_url).to_owned()),
                machine: None,
            })
            .await
            .expect_err("in-process LinkThreadPullRequest must reject invalid URL");
        assert_eq!(direct.reason, "invalid_request");
    }

    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn git_run_action_streams_live_hook_progress_before_command_result() {
    use std::os::unix::fs::PermissionsExt;

    let data = TempDir::new().unwrap();
    let (_repo_root, _bare, work) = init_repo_with_origin();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // Gate files prove progress frames arrive over WS *while* the pre-commit hook is still running
    // (AGENTS.md fake-child rule: synchronize on readiness/release files, never fixed sleeps).
    let gate_dir = TempDir::new().unwrap();
    let release_file = gate_dir.path().join("release");
    let hook_path = work.join(".git").join("hooks").join("pre-commit");
    let hook_script = format!(
        "#!/bin/sh\nprintf 'hook-stdout-live\\n'\nprintf 'hook-stderr-live\\n' >&2\nwhile [ ! -f '{}' ]; do sleep 0.02; done\nprintf 'hook-done-line\\n'\nexit 0\n",
        release_file.display()
    );
    std::fs::write(&hook_path, hook_script).unwrap();
    let mut perms = std::fs::metadata(&hook_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook_path, perms).unwrap();

    std::fs::write(work.join("live_hook.txt"), "streaming test\n").unwrap();

    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "live-hook-1",
            "clientRequestId": "live-hook-key-1",
            "cwd": cwd,
            "action": "commit",
            "commitMessage": "feat: live hook streaming",
            "threadId": thread_id,
        }),
    )
    .await;

    // Collect live progress frames BEFORE releasing the hook — command_result MUST NOT arrive yet.
    let mut saw_phase = false;
    let mut saw_hook_started = false;
    let mut saw_stdout = false;
    let mut saw_stderr = false;
    while !(saw_phase && saw_hook_started && saw_stdout && saw_stderr) {
        let frame = recv_until(&mut ws, |v| v["reqId"] == "live-hook-1").await;
        assert_eq!(
            frame["type"], "git_action_progress",
            "expected git_action_progress while hook is blocked, got {frame}"
        );
        match frame["event"]["kind"].as_str() {
            Some("phase_started") if frame["event"]["label"] == "Committing..." => saw_phase = true,
            Some("hook_started") if frame["event"]["hookName"] == "pre-commit" => {
                saw_hook_started = true
            }
            Some("hook_output") if frame["event"]["text"] == "hook-stdout-live" => {
                saw_stdout = true
            }
            Some("hook_output")
                if frame["event"]["stream"] == "stderr"
                    && frame["event"]["text"] == "hook-stderr-live" =>
            {
                saw_stderr = true
            }
            _ => {}
        }
    }

    // Release the hook so git commit finishes, then verify hook_finished precedes command_result.
    std::fs::write(&release_file, "go").unwrap();
    let mut saw_done_line = false;
    let mut saw_hook_finished = false;
    let result = loop {
        let frame = recv_until(&mut ws, |v| v["reqId"] == "live-hook-1").await;
        if frame["type"] == "command_result" {
            break frame;
        }
        assert_eq!(frame["type"], "git_action_progress", "{frame}");
        match frame["event"]["kind"].as_str() {
            Some("hook_output") if frame["event"]["text"] == "hook-done-line" => {
                saw_done_line = true
            }
            Some("hook_finished")
                if frame["event"]["hookName"] == "pre-commit"
                    && frame["event"]["exitCode"] == 0 =>
            {
                saw_hook_finished = true
            }
            _ => {}
        }
    };
    assert!(saw_done_line, "missed hook-done-line before command_result");
    assert!(
        saw_hook_finished,
        "missed hook_finished before command_result"
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["value"]["gitAction"]["commit"]["status"], "created");

    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn git_status_refresh_upstream_branch_changes_provider_and_fetch_interval_setting() {
    let data = TempDir::new().unwrap();
    let (_repo_root, bare, work) = init_repo_with_origin();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // 1. UpdateSettings persists `automaticGitFetchInterval` and rejects values above 24h.
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "set-interval-1",
            "clientRequestId": "set-interval-key-1",
            "automaticGitFetchInterval": 45_000,
        }),
    )
    .await;
    let set_ok = recv_command_result(&mut ws, "set-interval-1").await;
    assert_eq!(set_ok["ok"], true, "{set_ok}");

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "sub-settings-interval",
        }),
    )
    .await;
    let settings_frame = recv_until(&mut ws, |v| {
        v["type"] == "settings" && v["subId"] == "sub-settings-interval"
    })
    .await;
    assert_eq!(
        settings_frame["settings"]["automaticGitFetchInterval"], 45_000,
        "{settings_frame}"
    );

    // 2. Push a new commit to the bare origin from a sibling clone -> passive git_status sees
    // behindCount == 0, while `refreshUpstream: true` updates behindCount == 1 without FETCH_HEAD.
    let peer_dir = TempDir::new().unwrap();
    let peer = peer_dir.path().join("peer");
    let clone_out = std::process::Command::new("git")
        .args([
            "clone",
            "-q",
            bare.to_str().unwrap(),
            peer.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(clone_out.status.success());
    for args in [
        &["config", "user.name", "Peer"][..],
        &["config", "user.email", "peer@example.com"][..],
    ] {
        let s = std::process::Command::new("git")
            .current_dir(&peer)
            .args(args)
            .status()
            .unwrap();
        assert!(s.success());
    }
    std::fs::write(peer.join("upstream_push.txt"), "upstream\n").unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-q", "-m", "upstream commit"][..],
        &["push", "-q", "origin", "main"][..],
    ] {
        let s = std::process::Command::new("git")
            .current_dir(&peer)
            .args(args)
            .status()
            .unwrap();
        assert!(s.success());
    }
    let fetch_head = work.join(".git").join("FETCH_HEAD");
    let _ = std::fs::remove_file(&fetch_head);

    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "gs-before",
            "clientRequestId": "gs-before-key",
            "cwd": cwd,
            "threadId": thread_id,
            "includeBranchChanges": true,
        }),
    )
    .await;
    let before = recv_command_result(&mut ws, "gs-before").await;
    assert_eq!(before["ok"], true, "{before}");
    assert_eq!(before["value"]["gitStatus"]["behindCount"], 0, "{before}");
    assert_eq!(
        before["value"]["gitStatus"]["branchChanges"]["baseRef"],
        serde_json::Value::Null,
        "{before}"
    );

    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "gs-refresh",
            "clientRequestId": "gs-refresh-key",
            "cwd": cwd,
            "threadId": thread_id,
            "includeBranchChanges": true,
            "refreshUpstream": true,
        }),
    )
    .await;
    let refreshed = recv_command_result(&mut ws, "gs-refresh").await;
    assert_eq!(refreshed["ok"], true, "{refreshed}");
    assert_eq!(
        refreshed["value"]["gitStatus"]["behindCount"], 1,
        "{refreshed}"
    );
    assert!(!fetch_head.exists(), "FETCH_HEAD must not be written");

    // 3. Configure a GitLab remote URL (with embedded creds) -> sourceControlProvider strips creds.
    let set_url = std::process::Command::new("git")
        .current_dir(&work)
        .args([
            "remote",
            "set-url",
            "origin",
            "https://user:secret@gitlab.com/group/repo.git",
        ])
        .status()
        .unwrap();
    assert!(set_url.success());
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "gs-provider",
            "clientRequestId": "gs-provider-key",
            "cwd": cwd,
            "threadId": thread_id,
        }),
    )
    .await;
    let with_provider = recv_command_result(&mut ws, "gs-provider").await;
    assert_eq!(with_provider["ok"], true, "{with_provider}");
    assert_eq!(
        with_provider["value"]["gitStatus"]["sourceControlProvider"],
        json!({
            "kind": "gitlab",
            "name": "GitLab",
            "baseUrl": "https://gitlab.com",
        }),
        "{with_provider}"
    );

    host.shutdown().await;
    server.abort();
}

#[path = "support/vcs_ready.rs"]
mod vcs_ready;

#[tokio::test]
async fn vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval() {
    let (_repo_dir, bare, work) = init_repo_with_origin();
    std::fs::create_dir_all(work.join("src/nested")).unwrap();
    std::fs::write(work.join("src/nested/file.txt"), "aaa\n").unwrap();
    for args in [
        &["add", "src/nested/file.txt"][..],
        &["commit", "-q", "-m", "add nested file"][..],
        &["push", "-q", "origin", "main"][..],
    ] {
        let s = std::process::Command::new("git")
            .current_dir(&work)
            .args(args)
            .status()
            .unwrap();
        assert!(s.success());
    }

    let data = TempDir::new().unwrap();
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), None).await;
    let thread_id = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // 1. Capability flag host-handler test: host_status advertises vcsLiveStatus: true even without forge service.
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs-vcs"}),
    )
    .await;
    let hs = recv_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs-vcs"
    })
    .await;
    assert_eq!(hs["vcsLiveStatus"], true, "{hs}");

    // 1b. Pin automaticGitFetchInterval to 0 before subscribing so background auto-fetch
    // cannot race the local-edit assertions in Steps 3-4; Step 5 explicitly enables it.
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "set-init-off-fetch",
            "clientRequestId": "set-init-off-fetch-key",
            "automaticGitFetchInterval": 0,
        }),
    )
    .await;
    let set_init_off = recv_command_result(&mut ws, "set-init-off-fetch").await;
    assert_eq!(set_init_off["ok"], true, "{set_init_off}");

    // 2. Open live subscribe_vcs_status + subscribe_vcs_branch subscriptions.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_status",
            "subId": "sub-vcs-live",
            "cwd": cwd,
            "threadId": thread_id,
            "includeBranchChanges": true,
        }),
    )
    .await;
    let initial = recv_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed" && v["subId"] == "sub-vcs-live"
    })
    .await;
    let initial_revision = initial["revision"].as_u64().expect("revision");
    assert_eq!(initial["updateKind"], "snapshot", "{initial}");
    assert_eq!(initial["status"]["refName"], "main", "{initial}");
    assert_eq!(initial["status"]["behindCount"], 0, "{initial}");
    assert_eq!(
        initial["status"]["hasWorkingTreeChanges"], false,
        "{initial}"
    );

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_branch",
            "subId": "sub-branch-live",
            "cwd": cwd,
            "threadId": thread_id,
        }),
    )
    .await;
    let init_branch = recv_until(&mut ws, |v| {
        v["type"] == "vcs_branch_changed" && v["subId"] == "sub-branch-live"
    })
    .await;
    assert_eq!(init_branch["refName"], "main", "{init_branch}");
    assert_eq!(init_branch["isRepo"], true, "{init_branch}");

    let rev1 = vcs_ready::wait_live(
        &mut ws,
        &work,
        "src/nested/file.txt",
        "sub-vcs-live",
        "sub-branch-live",
    )
    .await;
    assert!(rev1 > initial_revision);

    // 3. Subdir edit + same-line-count edit both push live vcs_status_changed with rising revision.
    // Match `updateKind == "local"` explicitly so a delayed OS watcher `RemoteRef` event from
    // setup's `git push` (e.g. macOS FSEvents) cannot race ahead of the local revision.
    std::fs::write(work.join("src/nested/file.txt"), "bbb\n").unwrap();
    let edit1 = recv_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed"
            && v["subId"] == "sub-vcs-live"
            && v["revision"].as_u64().unwrap_or(0) > rev1
            && v["updateKind"] == "local"
            && v["status"]["hasWorkingTreeChanges"] == true
    })
    .await;
    let rev2 = edit1["revision"].as_u64().unwrap();
    assert_eq!(edit1["updateKind"], "local", "{edit1}");
    assert_eq!(edit1["status"]["workingTree"]["insertions"], 1, "{edit1}");
    assert_eq!(edit1["status"]["workingTree"]["deletions"], 1, "{edit1}");

    std::fs::write(work.join("src/nested/file.txt"), "ccc\n").unwrap();
    let edit2 = recv_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed"
            && v["subId"] == "sub-vcs-live"
            && v["revision"].as_u64().unwrap_or(0) > rev2
            && v["updateKind"] == "local"
            && v["status"]["hasWorkingTreeChanges"] == true
    })
    .await;
    let rev3 = edit2["revision"].as_u64().unwrap();
    assert_eq!(edit2["updateKind"], "local", "{edit2}");
    assert!(rev3 > rev2, "same-line-count edit must advance revision");

    // 4. External CLI git add + commit + branch switch push both status and branch updates live.
    for args in [
        &["add", "src/nested/file.txt"][..],
        &["commit", "-q", "-m", "cli commit"][..],
        &["checkout", "-q", "-b", "feat/cli-live"][..],
    ] {
        let s = std::process::Command::new("git")
            .current_dir(&work)
            .args(args)
            .status()
            .unwrap();
        assert!(s.success());
    }
    let mut feat_rev: Option<u64> = None;
    let mut saw_branch_frame = false;
    tokio::time::timeout(Duration::from_secs(30), async {
        while !(feat_rev.is_some() && saw_branch_frame) {
            let frame = recv_until(&mut ws, |v| {
                v["subId"] == "sub-vcs-live" || v["subId"] == "sub-branch-live"
            })
            .await;
            if frame["type"] == "vcs_status_changed"
                && frame["revision"].as_u64().unwrap_or(0) > rev3
                && frame["status"]["refName"] == "feat/cli-live"
                && frame["status"]["hasWorkingTreeChanges"] == false
            {
                feat_rev = frame["revision"].as_u64();
            }
            if frame["type"] == "vcs_branch_changed" && frame["refName"] == "feat/cli-live" {
                saw_branch_frame = true;
            }
        }
    })
    .await
    .expect("both status and branch streams should reflect CLI checkout");
    let rev4 = feat_rev.expect("feat/cli-live status revision");

    // Switch back to main and test lifecycle-bound automaticGitFetchInterval + vcs_refresh_upstream.
    let s = std::process::Command::new("git")
        .current_dir(&work)
        .args(["checkout", "-q", "main"])
        .status()
        .unwrap();
    assert!(s.success());
    let back_to_main = recv_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed"
            && v["subId"] == "sub-vcs-live"
            && v["revision"].as_u64().unwrap_or(0) > rev4
            && v["status"]["refName"] == "main"
    })
    .await;
    let rev5 = back_to_main["revision"].as_u64().unwrap();

    // 5. Lower automaticGitFetchInterval to 150ms via update_settings -> peer push auto-updates behindCount!
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "set-fast-fetch",
            "clientRequestId": "set-fast-fetch-key",
            "automaticGitFetchInterval": 150,
        }),
    )
    .await;
    let set_fast = recv_command_result(&mut ws, "set-fast-fetch").await;
    assert_eq!(set_fast["ok"], true, "{set_fast}");

    let peer_dir = TempDir::new().unwrap();
    let peer = peer_dir.path().join("peer");
    assert!(
        std::process::Command::new("git")
            .args([
                "clone",
                "-q",
                bare.to_str().unwrap(),
                peer.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    for args in [
        &["config", "user.name", "Peer"][..],
        &["config", "user.email", "peer@example.com"][..],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&peer)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(peer.join("remote_1.txt"), "one\n").unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-q", "-m", "remote 1"][..],
        &["push", "-q", "origin", "main"][..],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&peer)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }

    let auto_behind = recv_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed"
            && v["subId"] == "sub-vcs-live"
            && v["revision"].as_u64().unwrap_or(0) > rev5
            && v["updateKind"] == "remote"
            && v["status"]["behindCount"] == 1
    })
    .await;
    let rev6 = auto_behind["revision"].as_u64().unwrap();
    assert_eq!(auto_behind["updateKind"], "remote", "{auto_behind}");

    // 6. Disable automatic fetching (0), drain any in-flight auto-fetch started before the
    //    disable took effect, push a second commit, and verify explicit vcs_refresh_upstream
    //    updates behindCount == 2 and broadcasts to active subscribers.
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "set-off-fetch",
            "clientRequestId": "set-off-fetch-key",
            "automaticGitFetchInterval": 0,
        }),
    )
    .await;
    let set_off = recv_command_result(&mut ws, "set-off-fetch").await;
    assert_eq!(set_off["ok"], true, "{set_off}");

    send_json(
        &mut ws,
        json!({
            "type": "vcs_refresh_upstream",
            "reqId": "req-drain-fetch",
            "clientRequestId": "cid-drain-fetch",
            "cwd": cwd,
            "threadId": thread_id,
            "includeBranchChanges": true,
        }),
    )
    .await;
    let drained = recv_command_result(&mut ws, "req-drain-fetch").await;
    assert_eq!(drained["ok"], true, "{drained}");
    assert_eq!(drained["value"]["gitStatus"]["behindCount"], 1, "{drained}");

    std::fs::write(peer.join("remote_2.txt"), "two\n").unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-q", "-m", "remote 2"][..],
        &["push", "-q", "origin", "main"][..],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&peer)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }

    send_json(
        &mut ws,
        json!({
            "type": "vcs_refresh_upstream",
            "reqId": "req-refresh-up",
            "clientRequestId": "cid-refresh-up",
            "cwd": cwd,
            "threadId": thread_id,
            "includeBranchChanges": true,
        }),
    )
    .await;
    let mut saw_cmd = false;
    let mut saw_push = false;
    tokio::time::timeout(Duration::from_secs(30), async {
        while !(saw_cmd && saw_push) {
            let frame = recv_until(&mut ws, |v| {
                v["reqId"] == "req-refresh-up" || v["subId"] == "sub-vcs-live"
            })
            .await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-refresh-up" {
                assert_eq!(frame["ok"], true, "{frame}");
                assert_eq!(frame["value"]["gitStatus"]["behindCount"], 2, "{frame}");
                saw_cmd = true;
            }
            if frame["type"] == "vcs_status_changed"
                && frame["subId"] == "sub-vcs-live"
                && frame["revision"].as_u64().unwrap_or(0) > rev6
                && frame["updateKind"] == "remote"
                && frame["status"]["behindCount"] == 2
            {
                saw_push = true;
            }
        }
    })
    .await
    .expect("vcs_refresh_upstream must return behindCount=2 and broadcast live");

    send_json(
        &mut ws,
        json!({"type": "unsubscribe", "subId": "sub-vcs-live"}),
    )
    .await;
    send_json(
        &mut ws,
        json!({"type": "unsubscribe", "subId": "sub-branch-live"}),
    )
    .await;
    host.shutdown().await;
    server.abort();
}

#[path = "forge_wiring/pr_writes.rs"]
mod pr_write_wiring;

#[cfg(unix)]
#[path = "forge_wiring/cli_credentials.rs"]
mod cli_credential_wiring;

#[path = "forge_wiring/github_app.rs"]
mod github_app_wiring;

#[tokio::test]
async fn git_status_reads_repository_parent_only_on_request() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/fork/project.git",
        ],
    );
    run_git(
        &work,
        &[
            "remote",
            "add",
            "upstream",
            "https://github.com/upstream/project.git",
        ],
    );
    run_git(
        &work,
        &[
            "remote",
            "add",
            "other",
            "https://github.com/unrelated/project.git",
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let (host, mut ws, server) = start_ws_host(data.path(), backend, MockPrDriver::new()).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(
        &mut ws,
        json!({"type":"subscribe_host_status","subId":"parent-cap"}),
    )
    .await;
    let status = recv_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "parent-cap"
    })
    .await;
    assert!(
        status["pullRequestMethods"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == "git_repository_parent")),
        "{status}"
    );
    send_json(&mut ws, json!({"type":"git_status","reqId":"plain-parent","clientRequestId":"plain-parent","cwd":work,"threadId":thread_id})).await;
    let plain = recv_until(&mut ws, |v| v["reqId"] == "plain-parent").await;
    assert!(
        plain["value"]["gitStatus"]
            .get("repositoryParent")
            .is_none()
    );
    send_json(&mut ws, json!({"type":"git_status","reqId":"read-parent","clientRequestId":"read-parent","cwd":work,"threadId":thread_id,"includeRepositoryParent":true})).await;
    let result = recv_until(&mut ws, |v| v["reqId"] == "read-parent").await;
    assert_eq!(
        result["value"]["gitStatus"]["repositoryParent"],
        json!(["fork/project", "upstream/project"]),
        "{result}"
    );
    send_json(&mut ws, json!({"type":"git_status","reqId":"parent-and-templates","clientRequestId":"parent-and-templates","cwd":work,"threadId":thread_id,"includeRepositoryParent":true,"prTemplatesBase":"main"})).await;
    let combined = recv_until(&mut ws, |v| v["reqId"] == "parent-and-templates").await;
    assert_eq!(combined["ok"], true, "{combined}");
    assert_eq!(
        combined["value"]["gitStatus"]["repositoryParent"],
        json!(["fork/project", "upstream/project"]),
        "{combined}"
    );
    assert_eq!(
        combined["value"]["gitStatus"]["prTemplates"],
        json!([]),
        "{combined}"
    );
    assert_eq!(
        result["value"]["gitStatus"]["repositoryParentRemote"],
        "upstream"
    );
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "upstream",
            "https://github.com/unrelated/project.git",
        ],
    );
    send_json(&mut ws, json!({"type":"git_status","reqId":"parent-missing","clientRequestId":"parent-missing","cwd":work,"threadId":thread_id,"includeRepositoryParent":true})).await;
    let missing = recv_until(&mut ws, |v| v["reqId"] == "parent-missing").await;
    assert!(
        missing["value"]["gitStatus"]
            .get("repositoryParentRemote")
            .is_none(),
        "{missing}"
    );
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn git_status_reads_templates_from_verified_parent_base() {
    let (repo, _bare, work) = init_repo_with_origin();
    std::fs::create_dir_all(work.join(".github")).unwrap();
    std::fs::write(
        work.join(".github/pull_request_template.md"),
        "Fork template",
    )
    .unwrap();
    run_git(&work, &["add", ".github/pull_request_template.md"]);
    run_git(&work, &["commit", "-m", "fork template"]);
    run_git(&work, &["push", "origin", "main"]);
    run_git(&work, &["checkout", "-b", "parent-template-source"]);
    std::fs::write(
        work.join(".github/pull_request_template.md"),
        "Parent template",
    )
    .unwrap();
    run_git(&work, &["add", ".github/pull_request_template.md"]);
    run_git(&work, &["commit", "-m", "parent template"]);
    let parent = repo.path().join("parent.git");
    std::fs::create_dir_all(&parent).unwrap();
    run_git(&parent, &["init", "--bare", "--initial-branch=main"]);
    run_git(
        &work,
        &["remote", "add", "upstream", parent.to_str().unwrap()],
    );
    run_git(&work, &["push", "upstream", "HEAD:refs/heads/main"]);
    run_git(&work, &["fetch", "upstream", "main"]);
    run_git(&work, &["remote", "set-head", "upstream", "main"]);
    run_git(&work, &["checkout", "-b", "feature", "origin/main"]);
    let data = tempfile::tempdir().unwrap();
    let wrapper = data.path().join("git-wrapper");
    write_test_script(
        &wrapper,
        r#"#!/bin/sh
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    );
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        git: goat2_host::worktree::git::Git::new(wrapper),
        ..Default::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(config)).await;
    let thread_id = start_thread(&host, &work).await;
    for (id, base, target_parent, expected) in [
        ("fork-templates", "main", false, "Fork template"),
        ("parent-templates", "main", true, "Parent template"),
        ("parent-default-templates", "", true, "Parent template"),
    ] {
        let mut request = json!({"type":"git_status","reqId":id,"clientRequestId":id,"cwd":work,"threadId":thread_id,"prTemplatesBase":base});
        if target_parent {
            request["prTemplatesTargetParent"] = true.into();
            request["includeRepositoryParent"] = true.into();
        }
        send_json(&mut ws, request).await;
        let result = recv_command_result(&mut ws, id).await;
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(
            result["value"]["gitStatus"]["prTemplates"],
            json!([[".github/pull_request_template.md", expected]]),
            "{result}"
        );
        if target_parent {
            assert_eq!(
                result["value"]["gitStatus"]["repositoryParentRemote"], "upstream",
                "{result}"
            );
        }
    }
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn create_pr_targets_verified_parent_and_pushes_fork_over_websocket() {
    let (_repo, bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "config",
            &format!("url.{}.insteadOf", bare.display()),
            "https://github.com/fork/project.git",
        ],
    );
    run_git(
        &work,
        &["remote", "add", "upstream", bare.to_str().unwrap()],
    );
    run_git(&work, &["fetch", "upstream", "main"]);
    run_git(&work, &["checkout", "-b", "feature"]);
    std::fs::write(work.join("fork.txt"), "fork change\n").unwrap();
    run_git(&work, &["add", "fork.txt"]);
    run_git(&work, &["commit", "-m", "fork change"]);
    let data = tempfile::tempdir().unwrap();
    let wrapper = data.path().join("git-wrapper");
    write_test_script(
        &wrapper,
        r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    );
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver.clone()),
        git: goat2_host::worktree::git::Git::new(wrapper),
        ..Default::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(config)).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_run_action","reqId":"fork-create","clientRequestId":"fork-create","cwd":work,"threadId":thread_id,"action":"create_pr","prTitle":"Fork fix","prBaseBranch":"main","prTargetParent":true})).await;
    let result = recv_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "fork-create"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let created = driver.last_create.lock().unwrap().clone().unwrap();
    assert_eq!(created.base_remote, "upstream");
    assert_eq!(created.head_remote, "origin");
    assert_eq!(
        created.expected_base_repository.as_deref(),
        Some("github.com/upstream/project")
    );
    assert_eq!(
        created.expected_head_repository.as_deref(),
        Some("github.com/fork/project")
    );
    assert_eq!(
        run_git(&work, &["rev-parse", "refs/remotes/origin/feature"]),
        run_git(&work, &["rev-parse", "HEAD"])
    );
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn fork_parent_host_swap_is_refused_before_mutation() {
    let (_repo, bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &["remote", "add", "upstream", bare.to_str().unwrap()],
    );
    run_git(&work, &["fetch", "upstream", "main"]);
    run_git(&work, &["checkout", "-b", "host-swap"]);
    let initial_head = run_git(&work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("host-swap.txt"), "uncommitted\n").unwrap();
    let initial_status = run_git(&work, &["status", "--porcelain=v1"]);
    let data = tempfile::tempdir().unwrap();
    let marker = data.path().join("swap-ready");
    let push_marker = data.path().join("push-attempted");
    let wrapper = data.path().join("git-wrapper");
    write_test_script(
        &wrapper,
        &format!(
            r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  host=github.com
  [ -f {marker} ] && host=enterprise.example
  case "$last" in
    origin) echo "https://$host/fork/project.git"; exit 0;;
    upstream) echo "https://$host/upstream/project.git"; exit 0;;
  esac
fi
if [ "$1" = push ]; then
  : > {push_marker}
  exit 1
fi
exec git "$@"
"#,
            marker = shell_quote_test_path(&marker),
            push_marker = shell_quote_test_path(&push_marker)
        ),
    );
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    *backend.parent_host_swap_marker.lock().unwrap() = Some(marker.clone());
    let driver = MockPrDriver::new();
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver.clone()),
        git: goat2_host::worktree::git::Git::new(wrapper),
        ..Default::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(config)).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_run_action","reqId":"host-swap","clientRequestId":"host-swap","cwd":work,"threadId":thread_id,"action":"commit_push_pr","commitMessage":"should not commit","prTitle":"Host swap","prBaseBranch":"main","prTargetParent":true})).await;
    let result = recv_command_result(&mut ws, "host-swap").await;
    assert!(
        marker.exists(),
        "parent metadata must be read before host swap"
    );
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(result["error"]["reason"], "failed_precondition", "{result}");
    assert_eq!(
        result["error"]["message"], "The fork remote changed while resolving the target.",
        "{result}"
    );
    assert!(result["error"]["details"].is_null(), "{result}");
    assert_eq!(
        run_git(&work, &["status", "--porcelain=v1"]),
        initial_status,
        "index and worktree must remain unchanged"
    );
    assert_eq!(
        run_git(&work, &["rev-parse", "HEAD"]),
        initial_head,
        "must refuse before committing"
    );
    assert!(
        !push_marker.exists(),
        "must refuse before attempting a push"
    );
    assert_eq!(driver.created_calls.load(Ordering::SeqCst), 0);
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn fork_parent_host_swap_during_template_read_refuses_before_mutation() {
    let (_repo, bare, work) = init_repo_with_origin();
    std::fs::create_dir_all(work.join(".github")).unwrap();
    std::fs::write(work.join(".github/pull_request_template.md"), "Template").unwrap();
    run_git(&work, &["add", ".github/pull_request_template.md"]);
    run_git(&work, &["commit", "-m", "template"]);
    run_git(&work, &["push", "origin", "main"]);
    run_git(
        &work,
        &["remote", "add", "upstream", bare.to_str().unwrap()],
    );
    run_git(&work, &["fetch", "upstream", "main"]);
    run_git(&work, &["checkout", "-b", "template-host-swap"]);
    let initial_head = run_git(&work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("uncommitted.txt"), "uncommitted\n").unwrap();
    let initial_status = run_git(&work, &["status", "--porcelain=v1"]);
    let data = tempfile::tempdir().unwrap();
    let marker = data.path().join("swap-during-template");
    let push_marker = data.path().join("push-attempted");
    let wrapper = data.path().join("git-wrapper");
    write_test_script(
        &wrapper,
        &format!(
            r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = grep ]; then : > {marker}; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  host=github.com
  [ -f {marker} ] && host=enterprise.example
  case "$last" in
    origin) echo "https://$host/fork/project.git"; exit 0;;
    upstream) echo "https://$host/upstream/project.git"; exit 0;;
  esac
fi
if [ "$1" = push ]; then : > {push_marker}; exit 1; fi
exec git "$@"
"#,
            marker = shell_quote_test_path(&marker),
            push_marker = shell_quote_test_path(&push_marker)
        ),
    );
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver.clone()),
        git: goat2_host::worktree::git::Git::new(wrapper),
        ..Default::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(config)).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_run_action","reqId":"template-host-swap","clientRequestId":"template-host-swap","cwd":work,"threadId":thread_id,"action":"commit_push_pr","commitMessage":"should not commit","prTitle":"Host swap","prBaseBranch":"main","prTargetParent":true,"prTemplatePath":".github/pull_request_template.md"})).await;
    let result = recv_command_result(&mut ws, "template-host-swap").await;
    assert!(
        marker.exists(),
        "host must change while reading the template"
    );
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(
        run_git(&work, &["rev-parse", "HEAD"]),
        initial_head,
        "must refuse before committing"
    );
    assert_eq!(
        run_git(&work, &["status", "--porcelain=v1"]),
        initial_status,
        "index and worktree must remain unchanged"
    );
    assert!(
        !push_marker.exists(),
        "must refuse before attempting a push"
    );
    assert_eq!(driver.created_calls.load(Ordering::SeqCst), 0);
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn fork_parent_host_swap_at_push_is_refused() {
    let (_repo, bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &["remote", "add", "upstream", bare.to_str().unwrap()],
    );
    run_git(&work, &["fetch", "upstream", "main"]);
    run_git(&work, &["checkout", "-b", "push-host-swap"]);
    std::fs::write(work.join("fork.txt"), "fork change\n").unwrap();
    run_git(&work, &["add", "fork.txt"]);
    run_git(&work, &["commit", "-m", "fork change"]);
    let data = tempfile::tempdir().unwrap();
    let marker = data.path().join("swap-at-push");
    let push_marker = data.path().join("push-attempted");
    let wrapper = data.path().join("git-wrapper");
    write_test_script(
        &wrapper,
        &format!(
            r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = rev-parse ] && [ "$2" = --verify ] && [ "$3" = "HEAD^{{commit}}" ]; then : > {marker}; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  host=github.com
  if [ "$last" = upstream ] && [ -f {marker} ]; then host=enterprise.example; fi
  case "$last" in
    origin) echo "https://$host/fork/project.git"; exit 0;;
    upstream) echo "https://$host/upstream/project.git"; exit 0;;
  esac
fi
if [ "$1" = push ]; then
  : > {push_marker}
  exit 1
fi
exec git "$@"
"#,
            marker = shell_quote_test_path(&marker),
            push_marker = shell_quote_test_path(&push_marker)
        ),
    );
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver.clone()),
        git: goat2_host::worktree::git::Git::new(wrapper),
        ..Default::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(config)).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_run_action","reqId":"push-host-swap","clientRequestId":"push-host-swap","cwd":work,"threadId":thread_id,"action":"create_pr","prTitle":"Host swap","prBaseBranch":"main","prTargetParent":true})).await;
    let result = recv_command_result(&mut ws, "push-host-swap").await;
    assert!(marker.exists(), "host must change at the pinned push check");
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(
        result["error"]["message"], "The parent remote changed. Refresh and try again.",
        "{result}"
    );
    assert!(
        !push_marker.exists(),
        "must refuse before attempting a push"
    );
    assert_eq!(driver.created_calls.load(Ordering::SeqCst), 0);
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn fork_parent_host_swap_before_create_is_refused() {
    let (_repo, bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "config",
            &format!("url.{}.insteadOf", bare.display()),
            "https://github.com/fork/project.git",
        ],
    );
    run_git(
        &work,
        &["remote", "add", "upstream", bare.to_str().unwrap()],
    );
    run_git(&work, &["fetch", "upstream", "main"]);
    run_git(&work, &["checkout", "-b", "late-host-swap"]);
    std::fs::write(work.join("fork.txt"), "fork change\n").unwrap();
    run_git(&work, &["add", "fork.txt"]);
    run_git(&work, &["commit", "-m", "fork change"]);
    let data = tempfile::tempdir().unwrap();
    let marker = data.path().join("swap-before-create");
    let wrapper = data.path().join("git-wrapper");
    write_test_script(
        &wrapper,
        &format!(
            r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  host=github.com
  [ -f {marker} ] && host=enterprise.example
  case "$last" in
    origin) echo "https://$host/fork/project.git"; exit 0;;
    upstream) echo "https://$host/upstream/project.git"; exit 0;;
  esac
fi
exec git "$@"
"#,
            marker = shell_quote_test_path(&marker)
        ),
    );
    let backend =
        MockForgeBackend::with_detail(sample_detail(PullRequestChecksState::Passing, "success"));
    let driver = MockPrDriver::new();
    *driver.swap_on_find_marker.lock().unwrap() = Some(marker.clone());
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver.clone()),
        git: goat2_host::worktree::git::Git::new(wrapper),
        ..Default::default()
    };
    let (host, mut ws, server) = start_ws_host_with_config(data.path(), Some(config)).await;
    let thread_id = start_thread(&host, &work).await;
    send_json(&mut ws, json!({"type":"git_run_action","reqId":"late-host-swap","clientRequestId":"late-host-swap","cwd":work,"threadId":thread_id,"action":"create_pr","prTitle":"Host swap","prBaseBranch":"main","prTargetParent":true})).await;
    let result = recv_command_result(&mut ws, "late-host-swap").await;
    assert!(marker.exists(), "host must change after PR lookup");
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(
        result["error"]["message"], "The fork remote changed. Refresh and try again.",
        "{result}"
    );
    assert_eq!(driver.created_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        run_git(&work, &["rev-parse", "refs/remotes/origin/late-host-swap"]),
        run_git(&work, &["rev-parse", "HEAD"]),
        "the pre-swap push completed"
    );
    host.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn gh_create_uses_explicit_repository_for_renamed_fork() {
    let (_repo, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/upstream/project.git",
        ],
    );
    run_git(
        &work,
        &[
            "remote",
            "add",
            "fork",
            "https://github.com/fork/renamed.git",
        ],
    );
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("gh");
    write_test_script(
        &script,
        r#"#!/bin/sh
HOME="$(dirname "$0")"; export HOME
[ "$1" = api ] || exit 1
method=no; host=no; path=no; input=no
while [ "$#" -gt 0 ]; do
  [ "$1" = --method ] && [ "${2:-}" = POST ] && method=yes
  [ "$1" = --hostname ] && [ "${2:-}" = github.com ] && host=yes
  [ "$1" = repos/upstream/project/pulls ] && path=yes
  [ "$1" = --input ] && [ "${2:-}" = - ] && input=yes
  shift
done
[ "$method$host$path$input" = yesyesyesyes ] || exit 1
cat > "$HOME/request.json"
if [ -f "$HOME/bad" ]; then
  echo '{"number":88,"html_url":"https://github.com/upstream/project/pull/88","base":{"ref":"main","repo":{"full_name":"upstream/project"}},"head":{"ref":"topic","repo":{"full_name":"fork/other"}}}'
else
  echo '{"number":88,"html_url":"https://github.com/upstream/project/pull/88","base":{"ref":"main","repo":{"full_name":"upstream/project"}},"head":{"ref":"topic","repo":{"full_name":"fork/renamed"}}}'
fi
"#,
    );
    let driver = GhCliPrDriver::new(&script);
    let result = driver
        .create_pr(
            &work,
            CreatePrInput {
                head_branch: "topic".into(),
                head_remote: "fork".into(),
                base_branch: "main".into(),
                base_remote: "origin".into(),
                expected_head_sha: None,
                expected_base_repository: Some("github.com/upstream/project".into()),
                expected_head_repository: Some("github.com/fork/renamed".into()),
                title: "Fork fix".into(),
                body: "Body".into(),
                draft: true,
            },
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    let body: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("request.json")).unwrap()).unwrap();
    assert_eq!(body["head"], "fork:topic");
    assert_eq!(body["head_repo"], "fork/renamed");
    assert_eq!(body["base"], "main");
    assert_eq!(body["draft"], true);
    std::fs::write(dir.path().join("bad"), "bad fixture").unwrap();
    let bad = driver
        .create_pr(
            &work,
            CreatePrInput {
                head_branch: "topic".into(),
                head_remote: "fork".into(),
                base_branch: "main".into(),
                base_remote: "origin".into(),
                expected_head_sha: None,
                expected_base_repository: Some("github.com/upstream/project".into()),
                expected_head_repository: Some("github.com/fork/renamed".into()),
                title: "Fork fix".into(),
                body: "Body".into(),
                draft: true,
            },
        )
        .await;
    assert!(
        matches!(bad, Err(GitActionError::ForgeFailed(message)) if message.contains("may have been created"))
    );
}
