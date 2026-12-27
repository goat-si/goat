//! End-to-end integration tests for PR card state, headless PR discovery, UI watch toggle,
//! PR refresh epoch stream, progress vs terminal watch `backgroundWake`, unlink tombstone + watch
//! cleanup, and auto-settle on merge (`HostStatus.threadPrTracking == true`).

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, ModelSelection, PullRequestActor, PullRequestChecksState, PullRequestState,
    PullRequestSummary, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::forge::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
use goat2_host::forge::host::{ForgeHostConfig, ForgePollCadence};
use goat2_host::forge::protocol::{
    PullRequestActivity as ProtoActivity, PullRequestCheck as ProtoCheck,
    PullRequestDetail as ProtoDetail, PullRequestRemark as ProtoRemark,
};
use goat2_host::forge::{ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct MockBackend {
    detail: Mutex<ProtoDetail>,
    activity: Mutex<ProtoActivity>,
}

impl MockBackend {
    fn new(detail: ProtoDetail, activity: ProtoActivity) -> Arc<Self> {
        Arc::new(Self {
            detail: Mutex::new(detail),
            activity: Mutex::new(activity),
        })
    }
}

#[async_trait]
impl ForgeBackend for MockBackend {
    async fn read_pull_request(
        &self,
        _request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        Ok(self.detail.lock().unwrap().summary.clone())
    }

    async fn read_detail(
        &self,
        _request: &PullRequestRef,
    ) -> Result<ProtoDetail, ForgeBackendError> {
        Ok(self.detail.lock().unwrap().clone())
    }

    async fn read_activity(
        &self,
        _request: &PullRequestRef,
    ) -> Result<ProtoActivity, ForgeBackendError> {
        Ok(self.activity.lock().unwrap().clone())
    }
}

struct MockPrDriver {
    prs: Mutex<Vec<PullRequestSummary>>,
    fail_discovery: Mutex<Option<String>>,
    discovery_calls: AtomicUsize,
}

impl MockPrDriver {
    fn new(prs: Vec<PullRequestSummary>) -> Arc<Self> {
        Arc::new(Self {
            prs: Mutex::new(prs),
            fail_discovery: Mutex::new(None),
            discovery_calls: AtomicUsize::new(0),
        })
    }

    fn failing(message: &str) -> Arc<Self> {
        Arc::new(Self {
            prs: Mutex::new(Vec::new()),
            fail_discovery: Mutex::new(Some(message.to_owned())),
            discovery_calls: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl ForgePrDriver for MockPrDriver {
    async fn check_ready(&self, _cwd: &Path) -> Result<(), GitActionError> {
        Ok(())
    }

    async fn find_open_pr(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        if let Some(err) = self.fail_discovery.lock().unwrap().clone() {
            return Err(GitActionError::ForgeFailed(err));
        }
        Ok(self
            .prs
            .lock()
            .unwrap()
            .iter()
            .find(|pr| pr.head_branch == head_branch)
            .cloned())
    }

    async fn find_open_prs(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        self.discovery_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(err) = self.fail_discovery.lock().unwrap().clone() {
            return Err(GitActionError::ForgeFailed(err));
        }
        Ok(self
            .prs
            .lock()
            .unwrap()
            .iter()
            .filter(|pr| pr.head_branch == head_branch)
            .cloned()
            .collect())
    }

    async fn create_pr(
        &self,
        _cwd: &Path,
        _input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        Err(GitActionError::Unavailable("not used".into()))
    }
}

#[tokio::test]
async fn sweep_twenty_threads_on_one_branch_uses_one_discovery_lookup() {
    let (_repo, work) = init_branch_repo("feat/grouped-discovery");
    let data = tempfile::tempdir().unwrap();
    let backend = MockBackend::new(
        open_detail(42, "feat/grouped-discovery", "success"),
        empty_activity(),
    );
    let driver = MockPrDriver::new(Vec::new());
    // Do not start the reactor until the explicit sweep has been measured: thread-created
    // notifications otherwise race with the test's cache reset.
    let (store, _) = LaneAStore::open(data.path()).unwrap();
    let mut options = HostOptions::new(
        data.path().to_path_buf(),
        1,
        "ui-secret".into(),
        data.path().to_string_lossy().into_owned(),
    );
    options.forge = Some(ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver.clone()),
        text_generator: None,
        credential_source: None,
        cli_credentials: None,
        azure_credentials: None,
        gitea_credentials: None,
        github_app: None,
        gh_program: None,
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        git: Default::default(),
    });
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(data.path()).unwrap(),
    )
    .unwrap();
    for n in 0..20 {
        create_thread(&host, &format!("group-{n}"), &work).await;
    }
    host.forge().invalidate_discovery_cache_silent(&work, None);
    driver.discovery_calls.store(0, Ordering::SeqCst);
    host.sweep_pr_sync(false).await;
    assert_eq!(driver.discovery_calls.load(Ordering::SeqCst), 1);
    std::fs::write(work.join("new-commit.txt"), "change\n").unwrap();
    run_git(&work, &["add", "new-commit.txt"]);
    run_git(&work, &["commit", "-m", "new commit"]);
    host.sweep_pr_sync(false).await;
    assert_eq!(
        driver.discovery_calls.load(Ordering::SeqCst),
        2,
        "a new local HEAD must reset the empty-result backoff and cache"
    );
    run_git(&work, &["push"]);
    host.sweep_pr_sync(false).await;
    assert_eq!(
        driver.discovery_calls.load(Ordering::SeqCst),
        3,
        "an external push must reset the empty-result backoff and cache"
    );
    host.start(&[]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.forge().discovery_invalidation_receivers() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("discovery reactor did not subscribe");
    // The same invalidation is emitted by a successful push; an empty-result backoff must not
    // hide a PR that appeared after that push.
    host.forge().invalidate_discovery_cache(&work, None);
    tokio::time::timeout(Duration::from_secs(10), async {
        while driver.discovery_calls.load(Ordering::SeqCst) < 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("push invalidation did not wake discovery");
    host.shutdown().await;
}

fn run_git(cwd: &Path, args: &[&str]) {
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
}

fn init_branch_repo(branch: &str) -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let bare = root.path().join("origin.git");
    let work = root.path().join("work");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    run_git(&bare, &["init", "--bare", "-b", "main"]);
    run_git(&work, &["init", "-b", "main"]);
    std::fs::write(work.join("README.md"), "# init\n").unwrap();
    run_git(&work, &["add", "README.md"]);
    run_git(&work, &["commit", "-m", "init"]);
    run_git(
        &work,
        &["remote", "add", "origin", bare.to_str().expect("utf8")],
    );
    run_git(&work, &["push", "-u", "origin", "main"]);
    run_git(&work, &["checkout", "-b", branch]);
    std::fs::write(work.join("work.txt"), "branch\n").unwrap();
    run_git(&work, &["add", "work.txt"]);
    run_git(&work, &["commit", "-m", "work"]);
    run_git(&work, &["push", "-u", "origin", branch]);
    (root, work)
}

fn open_detail(number: u32, branch: &str, check_status: &str) -> ProtoDetail {
    let checks_state = match check_status {
        "pending" => PullRequestChecksState::Pending,
        "failure" => PullRequestChecksState::Failing,
        _ => PullRequestChecksState::Passing,
    };
    ProtoDetail {
        merge_queue: None,
        merge_queue_removal: None,
        merge_state_status: None,
        behind_by: None,
        closing_issues: None,
        maintainer_can_modify: None,
        can_edit_maintainer_edits: None,
        summary: PullRequestSummary {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: NonZeroU32::new(number).unwrap(),
            url: format!("https://github.com/owner/repo/pull/{number}"),
            state: PullRequestState::Open,
            title: format!("PR #{number} title"),
            head_branch: branch.into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: Some("2026-12-04T09:00:00Z".into()),
            synced_at: "2026-12-04T09:00:00Z".into(),
            author: None,
            additions: Some(10),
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
        body: Some("Body".into()),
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
        merge_capabilities: None,
    }
}

fn empty_activity() -> ProtoActivity {
    ProtoActivity {
        comments: Vec::new(),
        comments_truncated: false,
        review_threads_truncated: false,
        viewer: "bot-viewer".into(),
        check_runs: Vec::new(),
    }
}

async fn start_ws_host(
    data_dir: &Path,
    backend: Arc<MockBackend>,
    driver: Arc<MockPrDriver>,
    auto_settle_after: Option<Duration>,
) -> (Host, Ws, tokio::task::JoinHandle<()>) {
    // On the blocking pool: reopening after a restart waits for the previous host's store lock,
    // which a task on this (current-thread) runtime releases when it drops that host's last
    // clone (its WebSocket connection task outlives `server.abort()`). Waiting on the runtime
    // thread would keep that task from running until the store's lock wait ran out.
    let (store, _) = tokio::task::spawn_blocking({
        let data_dir = data_dir.to_path_buf();
        move || LaneAStore::open(&data_dir)
    })
    .await
    .unwrap()
    .unwrap();
    let mut opts = HostOptions::new(
        data_dir.to_path_buf(),
        1,
        "ui-secret".into(),
        data_dir.to_string_lossy().into_owned(),
    );
    opts.auto_settle_after = auto_settle_after;
    opts.auto_settle_sweep = Duration::from_secs(3600);
    opts.forge = Some(ForgeHostConfig {
        service: Some(ForgeService::new(backend)),
        pr_driver: Some(driver),
        text_generator: None,
        credential_source: None,
        cli_credentials: None,
        azure_credentials: None,
        gitea_credentials: None,
        github_app: None,
        gh_program: None,
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        git: Default::default(),
    });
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

async fn send_json(ws: &mut Ws, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn recv_until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    let mut seen = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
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

async fn create_thread(host: &Host, key: &str, cwd: &Path) -> ThreadId {
    create_thread_kind(host, key, cwd, ThreadKind::User, None).await
}

async fn create_thread_kind(
    host: &Host,
    key: &str,
    cwd: &Path,
    kind: ThreadKind,
    parent: Option<ThreadId>,
) -> ThreadId {
    let val = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: key.into(),
            client_request_id: key.into(),
            kind,
            title: Some("PR Card Thread".into()),
            project_id: None,
            bot_id: None,
            parent,
            side_chat_of: None,
            cwd: Some(cwd.to_string_lossy().into_owned()),
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            mode: None,
            workspace_strategy: None,
            text: None,
        })
        .await
        .unwrap();
    val.thread_id.expect("thread id")
}

#[tokio::test]
async fn child_completion_discovers_its_branch_without_linking_parent() {
    let (_parent_repo, parent_work) = init_branch_repo("feat/parent-branch");
    let (_child_repo, child_work) = init_branch_repo("feat/child-branch");
    let data = tempfile::tempdir().unwrap();
    let detail = open_detail(99, "feat/child-branch", "success");
    let driver = MockPrDriver::new(vec![detail.summary.clone()]);
    let (host, _ws, server) = start_ws_host(
        data.path(),
        MockBackend::new(detail, empty_activity()),
        driver,
        None,
    )
    .await;
    let parent = create_thread(&host, "child-test-parent", &parent_work).await;
    let child = create_thread_kind(
        &host,
        "child-test-worker",
        &child_work,
        ThreadKind::Worker,
        Some(parent.clone()),
    )
    .await;
    host.append(
        &child,
        vec![goat2_contracts::LogEvent::RunStarted(
            goat2_contracts::RunStarted {
                run_id: "child-run".into(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            },
        )],
    )
    .unwrap();
    tokio::task::yield_now().await;
    host.append(
        &child,
        vec![goat2_contracts::LogEvent::RunFinished(
            goat2_contracts::RunFinished {
                run_id: "child-run".into(),
                outcome: goat2_contracts::RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            },
        )],
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while host.forge().linked_thread_prs(&child).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("child PR was not discovered after completion");
    assert!(host.forge().linked_thread_prs(&parent).is_empty());
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn host_status_pr_refreshes_discovery_watch_toggle_unlink_and_auto_settle_on_merge() {
    let (_repo, work) = init_branch_repo("feat/card-sync");
    let data = tempfile::tempdir().unwrap();
    let detail = open_detail(42, "feat/card-sync", "pending");
    let backend = MockBackend::new(detail.clone(), empty_activity());
    let driver = MockPrDriver::new(vec![detail.summary.clone()]);
    // Inactivity timer explicitly OFF (None) so only PR merge auto-settlement can settle!
    let (host, mut ws, server) = start_ws_host(data.path(), backend.clone(), driver, None).await;

    // 1. HostStatus advertises threadPrTracking = true.
    send_json(
        &mut ws,
        json!({ "type": "subscribe_host_status", "subId": "hs-1" }),
    )
    .await;
    let status = recv_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs-1"
    })
    .await;
    assert_eq!(status["threadPrTracking"], json!(true));

    // 2. SubscribePullRequestRefreshes emits initial epoch.
    send_json(
        &mut ws,
        json!({ "type": "subscribe_pull_request_refreshes", "subId": "pr-ref-1" }),
    )
    .await;
    let init_ref = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_refreshes" && v["subId"] == "pr-ref-1"
    })
    .await;
    let epoch0 = init_ref["epoch"].as_u64().expect("initial epoch");

    // 3. Subscribe to cards and create thread on feat/card-sync.
    send_json(
        &mut ws,
        json!({ "type": "subscribe_cards", "subId": "cards-1" }),
    )
    .await;
    let _ = recv_until(&mut ws, |v| v["type"] == "cards_caught_up").await;

    let tid = create_thread(&host, "create-1", &work).await;
    let _ = recv_until(&mut ws, |v| {
        v["type"] == "card_changed" && v["card"]["id"] == tid.as_str()
    })
    .await;

    // 4. Headless PR sync discovers PR #42 and projects it onto ThreadCard.pullRequests.
    let _ = host.sync_thread_prs(&tid, true).await.unwrap();
    let served = host.serve_card(host.store().card(&tid).unwrap());
    let prs = served.pull_requests.as_ref().expect("card pull_requests");
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].number.get(), 42);
    assert_eq!(prs[0].state, PullRequestState::Open);
    assert!(!prs[0].watching);

    // 5. WatchThreadPullRequest { watching: true } starts watch -> watchHolding = true (pending check)
    //    and advances PullRequestRefreshes epoch.
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "w-on",
            "clientRequestId": "w-on",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 42 },
            "watching": true,
            "url": "https://github.com/owner/repo/pull/42"
        }),
    )
    .await;
    let w_on = recv_until(&mut ws, |v| v["reqId"] == "w-on").await;
    assert_eq!(w_on["ok"], json!(true), "{w_on}");
    let watched_card = host.serve_card(host.store().card(&tid).unwrap());
    let wpr = &watched_card.pull_requests.as_ref().unwrap()[0];
    assert!(wpr.watching);
    assert!(wpr.watch_holding, "pending check must hold Working/Waiting");
    assert!(wpr.watch_started_at.is_some());

    let ref_after_watch = recv_until(&mut ws, |v| {
        v["type"] == "pull_request_refreshes"
            && v["subId"] == "pr-ref-1"
            && v["epoch"].as_u64().unwrap_or(0) > epoch0
    })
    .await;
    let epoch1 = ref_after_watch["epoch"].as_u64().unwrap();
    assert!(epoch1 > epoch0);

    // 6. Active watch blocks merge auto-settlement even if PR summary says merged.
    let merged_at = chrono::Utc::now()
        .checked_add_signed(chrono::Duration::seconds(5))
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    {
        let mut d = backend.detail.lock().unwrap();
        d.summary.state = PullRequestState::Merged;
        d.summary.merged_at = Some(merged_at.clone());
        d.summary.closed_at = Some(merged_at.clone());
        d.checks = Some(vec![ProtoCheck {
            name: "ci/rust".into(),
            status: "success".into(),
            description: Some("passed".into()),
            url: None,
            required: Some(true),
            placeholder: None,
        }]);
    }
    // On GitHub a merge changes the PR's fingerprint, which sends the linked refresh past the
    // summary cache. This backend offers no fingerprint, so the refresh reads through the cache,
    // and the card-change PR sync in the background may have cached the open summary after the
    // watch start cleared it (under load the sync then stored Open and the watch stop below did
    // not settle). Drop it as the merge would.
    let link_cwd = host.forge().linked_thread_prs(&tid)[0].cwd.clone();
    host.forge().invalidate_pr(&PullRequestRef {
        cwd: link_cwd,
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(42).unwrap(),
    });
    let _ = host.sync_thread_prs(&tid, true).await.unwrap();
    assert_eq!(
        host.forge().linked_thread_prs(&tid)[0].summary.state,
        PullRequestState::Merged,
        "the sync must store the merge before the watch decides settlement"
    );
    assert!(
        host.store().card(&tid).unwrap().settled_at.is_none(),
        "active PR watch must block auto-settlement even when PR merged"
    );

    // 7. Stopping watch via WatchThreadPullRequest { watching: false } unblocks merge auto-settlement!
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "w-off",
            "clientRequestId": "w-off",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 42 },
            "watching": false
        }),
    )
    .await;
    let w_off = recv_until(&mut ws, |v| v["reqId"] == "w-off").await;
    assert_eq!(w_off["ok"], json!(true), "{w_off}");
    assert!(
        host.store().card(&tid).unwrap().settled_at.is_some(),
        "stopping watch on a merged PR with sidebarAutoSettleOnMerge=true must settle thread even when auto_settle_after=None"
    );

    // 8. Unsettle + test WatchThreadPullRequest on a merged PR is refused with failed_precondition.
    send_json(
        &mut ws,
        json!({
            "type": "unsettle_thread",
            "reqId": "unsettle-1",
            "clientRequestId": "unsettle-1",
            "threadId": tid.as_str()
        }),
    )
    .await;
    let _ = recv_until(&mut ws, |v| v["reqId"] == "unsettle-1").await;

    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "w-merged",
            "clientRequestId": "w-merged",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 42 },
            "watching": true
        }),
    )
    .await;
    let w_merged = recv_until(&mut ws, |v| v["reqId"] == "w-merged").await;
    assert_eq!(w_merged["ok"], json!(false));
    assert_eq!(w_merged["error"]["reason"], json!("failed_precondition"));

    // 9. Switch PR back to open, start watch, then UnlinkThreadPullRequest:
    //    must stop the active watch, clear card.pullRequests, record tombstone, and skip re-discovery.
    {
        let mut d = backend.detail.lock().unwrap();
        d.summary.state = PullRequestState::Open;
        d.summary.merged_at = None;
        d.summary.closed_at = None;
    }
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "w-on-2",
            "clientRequestId": "w-on-2",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 42 },
            "watching": true
        }),
    )
    .await;
    let w_on_2 = recv_until(&mut ws, |v| v["reqId"] == "w-on-2").await;
    assert_eq!(w_on_2["ok"], json!(true), "{w_on_2}");
    assert!(
        host.serve_card(host.store().card(&tid).unwrap())
            .pull_requests
            .as_ref()
            .unwrap()[0]
            .watching
    );

    send_json(
        &mut ws,
        json!({
            "type": "unlink_thread_pull_request",
            "reqId": "unlink-1",
            "clientRequestId": "unlink-1",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 42 }
        }),
    )
    .await;
    let unlink = recv_until(&mut ws, |v| v["reqId"] == "unlink-1").await;
    assert_eq!(unlink["ok"], json!(true), "{unlink}");
    assert!(
        host.serve_card(host.store().card(&tid).unwrap())
            .pull_requests
            .is_none(),
        "unlink must clear card.pullRequests"
    );
    // Subsequent headless discovery skips the unlinked tombstone!
    assert!(!host.sync_thread_prs(&tid, true).await.unwrap());
    assert!(
        host.serve_card(host.store().card(&tid).unwrap())
            .pull_requests
            .is_none()
    );

    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn pr_watch_progress_wake_sets_background_wake_and_human_turn_clears_it() {
    let (_repo, work) = init_branch_repo("feat/bg-wake");
    let data = tempfile::tempdir().unwrap();
    let detail = open_detail(77, "feat/bg-wake", "success");
    let backend = MockBackend::new(detail.clone(), empty_activity());
    let driver = MockPrDriver::new(vec![detail.summary.clone()]);
    let (host, mut ws, server) = start_ws_host(data.path(), backend.clone(), driver, None).await;

    let tid = create_thread(&host, "bg-create", &work).await;

    // Start watching PR #77 via WS.
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "bg-watch",
            "clientRequestId": "bg-watch",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 77 },
            "watching": true,
            "url": "https://github.com/owner/repo/pull/77"
        }),
    )
    .await;
    let w = recv_until(&mut ws, |v| v["reqId"] == "bg-watch").await;
    assert_eq!(w["ok"], json!(true), "{w}");
    // Passing check means watching = true, watch_holding = false!
    let card_before = host.serve_card(host.store().card(&tid).unwrap());
    let pr_before = &card_before.pull_requests.as_ref().unwrap()[0];
    assert!(pr_before.watching);
    assert!(
        !pr_before.watch_holding,
        "passing check must NOT hold Working/Waiting"
    );

    // Subscribe to cards so we wait deterministically for the progress-wake run to finish.
    send_json(
        &mut ws,
        json!({ "type": "subscribe_cards", "subId": "cards-bg" }),
    )
    .await;
    let _ = recv_until(&mut ws, |v| v["type"] == "cards_caught_up").await;

    // Add a new human reviewer comment in the future so pr_watch delivers a progress wake!
    let comment_at = chrono::Utc::now()
        .checked_add_signed(chrono::Duration::seconds(10))
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    backend.activity.lock().unwrap().comments.push(ProtoRemark {
        id: "cmt-1".into(),
        kind: "issue-comment".into(),
        author: Some(PullRequestActor {
            login: "reviewer".into(),
            name: Some("Reviewer".into()),
            avatar_url: None,
            is_bot: Some(false),
        }),
        body: "Please update the docs.".into(),
        created_at: comment_at,
        edited_at: None,
        url: Some("https://github.com/owner/repo/pull/77#issuecomment-1".into()),
        path: None,
        review_state: None,
    });

    host.sweep_pr_watch().await.unwrap();

    // Wait for the fake engine run triggered by the progress wake to complete.
    let finished_bg = recv_until(&mut ws, |v| {
        v["type"] == "card_changed"
            && v["card"]["id"] == tid.as_str()
            && v["card"]["status"] == "idle"
            && v["card"]["backgroundWake"] == json!(true)
    })
    .await;
    assert_eq!(finished_bg["card"]["backgroundWake"], json!(true));
    assert!(
        host.serve_card(host.store().card(&tid).unwrap())
            .background_wake
    );

    // Sending a normal human input clears backgroundWake on the next run!
    send_json(
        &mut ws,
        json!({
            "type": "send_input",
            "reqId": "human-1",
            "clientRequestId": "human-1",
            "threadId": tid.as_str(),
            "mode": "steer",
            "text": "Thanks, checking now."
        }),
    )
    .await;
    let _ = recv_until(&mut ws, |v| v["reqId"] == "human-1").await;
    let finished_human = recv_until(&mut ws, |v| {
        v["type"] == "card_changed"
            && v["card"]["id"] == tid.as_str()
            && v["card"]["status"] == "idle"
            && v["card"].get("backgroundWake").is_none()
    })
    .await;
    assert!(finished_human["card"].get("backgroundWake").is_none());
    assert!(
        !host
            .serve_card(host.store().card(&tid).unwrap())
            .background_wake
    );

    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn unlink_surfaces_watch_persistence_error_without_tombstoning() {
    let (_repo, work) = init_branch_repo("feat/unlink-err");
    let data = tempfile::tempdir().unwrap();
    let detail = open_detail(88, "feat/unlink-err", "pending");
    let backend = MockBackend::new(detail.clone(), empty_activity());
    let driver = MockPrDriver::new(vec![detail.summary.clone()]);
    let (host, mut ws, server) = start_ws_host(data.path(), backend, driver, None).await;

    let tid = create_thread(&host, "unlink-err-create", &work).await;
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "w-88",
            "clientRequestId": "w-88",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 88 },
            "watching": true
        }),
    )
    .await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "w-88").await["ok"],
        json!(true)
    );

    // Corrupt pr-watches.json path by replacing it with a directory so watch persistence fails.
    let watches_path = data.path().join("pr-watches.json");
    std::fs::remove_file(&watches_path).unwrap();
    std::fs::create_dir(&watches_path).unwrap();

    send_json(
        &mut ws,
        json!({
            "type": "unlink_thread_pull_request",
            "reqId": "unlink-fail",
            "clientRequestId": "unlink-fail",
            "threadId": tid.as_str(),
            "pullRequest": { "host": "github.com", "repository": "owner/repo", "number": 88 }
        }),
    )
    .await;
    let res = recv_until(&mut ws, |v| v["reqId"] == "unlink-fail").await;
    assert_eq!(
        res["ok"],
        json!(false),
        "unlink must surface watch persistence failure rather than silently succeeding: {res}"
    );
    // Link must remain visible (not tombstoned) so retry is clean and no hidden watch exists.
    assert_eq!(host.forge().linked_thread_prs(&tid).len(), 1);

    std::fs::remove_dir(&watches_path).unwrap();
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn pr_sync_refreshes_and_settles_linked_pr_even_when_branch_discovery_fails() {
    let (_repo, work) = init_branch_repo("feat/discovery-err");
    let data = tempfile::tempdir().unwrap();

    let open = open_detail(99, "feat/discovery-err", "success");
    let backend = MockBackend::new(open.clone(), empty_activity());
    let driver = MockPrDriver::failing("simulated forge discovery failure");
    let (host, _ws, server) = start_ws_host(data.path(), backend.clone(), driver, None).await;

    let tid = create_thread(&host, "discovery-err-create", &work).await;
    host.forge()
        .try_link_thread_pr(tid.clone(), work.clone(), open.summary.clone())
        .unwrap();

    // PR #99 merges on the forge while branch discovery returns an error!
    let merged_at = chrono::Utc::now()
        .checked_add_signed(chrono::Duration::seconds(5))
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    {
        let mut d = backend.detail.lock().unwrap();
        d.summary.state = PullRequestState::Merged;
        d.summary.merged_at = Some(merged_at.clone());
        d.summary.closed_at = Some(merged_at);
    }

    let _ = host.sync_thread_prs(&tid, false).await;

    let served = host.serve_card(host.store().card(&tid).unwrap());
    let prs = served
        .pull_requests
        .as_ref()
        .expect("linked PR still projected");
    assert_eq!(
        prs[0].state,
        PullRequestState::Merged,
        "branch discovery error must not suppress refreshing already-linked PRs"
    );
    assert!(
        host.store().card(&tid).unwrap().settled_at.is_some(),
        "linked PR refreshed to merged must still trigger auto-settlement despite discovery error"
    );

    server.abort();
    let _ = server.await;
    host.shutdown().await;
}

#[tokio::test]
async fn progress_wake_preserves_background_wake_flag_across_host_restart_before_run_start() {
    let (_repo, work) = init_branch_repo("feat/restart-bg");
    let data = tempfile::tempdir().unwrap();
    let detail = open_detail(55, "feat/restart-bg", "success");
    let backend = MockBackend::new(detail.clone(), empty_activity());
    let driver = MockPrDriver::new(vec![detail.summary.clone()]);

    // Phase 1: open host, create thread, accept a durable pr-watch:progress: input directly into
    // the log WITHOUT starting a run yet (simulating a crash right after durable InputAccepted).
    let tid = {
        let (host, ws, server) =
            start_ws_host(data.path(), backend.clone(), driver.clone(), None).await;
        let tid = create_thread(&host, "restart-bg-create", &work).await;
        let input_id = goat2_contracts::InputId::new("in_restart_progress_wake");
        let accepted = goat2_contracts::InputAccepted {
            input_id,
            text: "Update on pull request #55".into(),
            mode: goat2_contracts::InputMode::Followup,
            from: goat2_contracts::InputSource::System,
            kind: None,
            source: None,
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: "pr-watch:progress:wake_restart_55".into(),
            request_hash: None,
            starts_run: true,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        host.store()
            .append(
                &tid,
                vec![goat2_contracts::LogEvent::InputAccepted(accepted)],
            )
            .unwrap();
        drop(ws);
        server.abort();
        let _ = server.await;
        host.shutdown().await;
        tid
    };

    // Phase 2: reopen fresh Host on the same data_dir — in-memory progress_wake_inputs is empty!
    // Letting the fresh host start the restored queued input must still classify the run as
    // background_wake = true from the durable InputAccepted log line.
    let (host2, mut ws2, server2) = start_ws_host(data.path(), backend, driver, None).await;
    send_json(
        &mut ws2,
        json!({ "type": "subscribe_cards", "subId": "cards-restart" }),
    )
    .await;
    let _ = recv_until(&mut ws2, |v| v["type"] == "cards_caught_up").await;

    // Wait for the fresh host to start and finish the restored progress-wake run.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut saw_finished = false;
    while std::time::Instant::now() < deadline {
        if host2
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(l.event, goat2_contracts::LogEvent::RunFinished(_)))
        {
            saw_finished = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        saw_finished,
        "restored queued progress wake must run after host restart"
    );
    assert!(
        host2
            .serve_card(host2.store().card(&tid).unwrap())
            .background_wake,
        "restarted host must reconstruct backgroundWake=true from durable pr-watch:progress: InputAccepted"
    );

    server2.abort();
    let _ = server2.await;
    host2.shutdown().await;
}
