//! End-to-end HTTP MCP integration tests for Part 5 modular ops:
//! `worktree.status`, `worktree.handoff`, `project.clone`, `project.delete`,
//! `thread.diff`, and `queue.promote_to_steer`.

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{Router, extract::Path as AxumPath, http::StatusCode, routing::get};
use goat2_contracts::{
    ClientFrame, InputId, InputMode, ModelSelection, ProjectId, RuntimeMode, ThreadId, ThreadKind,
    ThreadStatus,
};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::mcp::part5_ops::{validate_and_normalize_repository, validate_target_dir};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};
use tokio::net::TcpListener;

struct TestEnv {
    host: Host,
    fake: FakeEngine,
    mcp_url: String,
    server_task: tokio::task::JoinHandle<()>,
}

impl TestEnv {
    async fn start(path: &Path, auto_finish: bool) -> Self {
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            ..HostOptions::new(
                path.to_path_buf(),
                1,
                "ui-token".into(),
                path.display().to_string(),
            )
        };
        let (store, _) = LaneAStore::open(path).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish,
            ..FakeScript::default()
        });
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap();

        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(host.clone()),
            Arc::new(McpChallengeStore::new()),
            false,
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mcp_url = format!("http://{addr}/mcp");
        host.set_mcp_url(mcp_url.clone());
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        host.start(&[]).await.unwrap();
        Self {
            host,
            fake,
            mcp_url,
            server_task,
        }
    }

    async fn shutdown(self) {
        let Self {
            host,
            fake: _,
            mcp_url: _,
            server_task,
        } = self;
        server_task.abort();
        let _ = server_task.await;
        host.shutdown().await;
        drop(host);
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("README.md"), "line 1\nline 2\n").unwrap();
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "-q", "-m", "initial commit"]);
}

async fn start_thread(
    host: &Host,
    req_id: &str,
    cwd: &Path,
    runtime_mode: RuntimeMode,
    project_id: Option<ProjectId>,
) -> ThreadId {
    let resp = host
        .command(ClientFrame::StartThread {
            attachments: None,
            machine: None,
            req_id: req_id.into(),
            client_request_id: format!("start-{req_id}"),
            kind: ThreadKind::User,
            title: Some(format!("thread-{req_id}")),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode: Some(runtime_mode),
            cwd: Some(cwd.display().to_string()),
            text: Some("boot".into()),
            mode: None,
            workspace_strategy: None,
            project_id,
        })
        .await
        .unwrap();
    resp.thread_id.expect("threadId")
}

async fn live_token(host: &Host, fake: &FakeEngine, id: &ThreadId) -> String {
    let start = Instant::now();
    loop {
        if let Some(token) = fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        }) && let Some(grant) = host.grant(&token)
            && host.caller(&grant).await.is_ok()
        {
            return token;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no live token");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn mcp_rpc(url: &str, token: &str, method: &str, params: Value) -> Value {
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let body: Value = res.json().await.unwrap();
    assert!(body.get("error").is_none(), "JSON-RPC error: {body}");
    body["result"].clone()
}

async fn mcp_tool(url: &str, token: &str, name: &str, arguments: Value) -> Value {
    let result = mcp_rpc(
        url,
        token,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    let text = result["content"][0]["text"]
        .as_str()
        .expect("MCP tool text response");
    serde_json::from_str(text).expect("JSON surface envelope")
}

async fn goat_call(url: &str, token: &str, path: &str, args: Value) -> Value {
    mcp_tool(
        url,
        token,
        "goat_call",
        json!({ "path": path, "args": args }),
    )
    .await
}

async fn goat_describe(url: &str, token: &str, args: Value) -> Value {
    mcp_tool(url, token, "goat_describe", args).await
}

/// Serve a bare git repo over loopback dumb HTTP (`http://127.0.0.1:<port>/sample.git`)
/// so `project.clone` runs a 100% real `git clone` without external network access.
async fn start_local_git_http_server(bare_repo: PathBuf) -> (String, tokio::task::JoinHandle<()>) {
    run_git(&bare_repo, &["update-server-info"]);
    let root = Arc::new(bare_repo);
    let app = Router::new().route(
        "/sample.git/{*tail}",
        get({
            let root = Arc::clone(&root);
            move |AxumPath(tail): AxumPath<String>| {
                let root = Arc::clone(&root);
                async move {
                    if tail.contains("..") {
                        return (StatusCode::BAD_REQUEST, Vec::new());
                    }
                    let path = root.join(tail);
                    match tokio::fs::read(&path).await {
                        Ok(bytes) => (StatusCode::OK, bytes),
                        Err(_) => (StatusCode::NOT_FOUND, Vec::new()),
                    }
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/sample.git"), task)
}

#[tokio::test]
async fn part5_catalog_examples_describe_validate_and_route_to_real_handlers() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let repo = dir.path().join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread(&env.host, "cat-check", &repo, RuntimeMode::FullAccess, None).await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    let catalog: Vec<Value> =
        serde_json::from_str(include_str!("../src/mcp/catalog/part5_ops.json"))
            .expect("valid part5_ops.json");
    assert_eq!(catalog.len(), 6);

    for entry in &catalog {
        let path = entry["path"].as_str().unwrap();
        let described = goat_describe(&env.mcp_url, &token, json!({ "path": path })).await;
        assert_eq!(
            described["status"], "ok",
            "describe failed for {path}: {described}"
        );
        assert_eq!(described["value"]["entry"]["path"], path);

        let example_args = entry["examples"][0]["args"].clone();
        // Skip network-calling example for project.clone (we test it below on loopback HTTP),
        // and verify all other canonical examples route directly to real handlers without
        // unknown_path / invalid_params / not_supported!
        if path == "project.clone" {
            // Confirm schema & URL validator accept the canonical example cleanly.
            let repo_arg = example_args["repository"].as_str().unwrap();
            assert!(validate_and_normalize_repository(repo_arg).is_ok());
            assert!(validate_target_dir(example_args["targetDir"].as_str().unwrap()).is_ok());
            continue;
        }
        let res = goat_call(&env.mcp_url, &token, path, example_args).await;
        if res["status"] == "error" {
            let reason = res["error"]["reason"].as_str().unwrap_or("");
            assert!(
                !matches!(reason, "unknown_path" | "invalid_params" | "not_supported"),
                "example for {path} hit routing/validation error: {res}"
            );
        }
    }

    // Empty clientRequestId must be rejected as invalid_params before key reservation.
    for (path, args) in [
        ("worktree.handoff", json!({ "clientRequestId": "   " })),
        (
            "project.clone",
            json!({ "repository": "acme/widgets", "clientRequestId": "" }),
        ),
        (
            "project.delete",
            json!({ "projectId": "p1", "confirm": true, "clientRequestId": "" }),
        ),
        (
            "queue.promote_to_steer",
            json!({ "queuedRunId": "inp_1", "clientRequestId": "  " }),
        ),
    ] {
        let res = goat_call(&env.mcp_url, &token, path, args).await;
        assert_eq!(
            res["status"], "error",
            "{path} should reject blank key: {res}"
        );
        assert_eq!(res["error"]["reason"], "invalid_params", "{path}: {res}");
    }

    env.shutdown().await;
}

#[tokio::test]
async fn worktree_status_and_handoff_bind_thread_and_replay_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let origin = base.join("origin.git");
    let repo = base.join("repo");

    std::fs::create_dir_all(&origin).unwrap();
    run_git(&origin, &["init", "--bare", "-q", "-b", "main"]);
    init_repo(&repo);
    run_git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    run_git(&repo, &["push", "-q", "-u", "origin", "main"]);
    // Create one local commit ahead of origin/main and two dirty entries.
    std::fs::write(repo.join("ahead.txt"), "one\n").unwrap();
    run_git(&repo, &["add", "ahead.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "ahead commit"]);
    std::fs::write(repo.join("README.md"), "modified\n").unwrap();
    std::fs::write(repo.join("untracked.txt"), "new\n").unwrap();

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread(&env.host, "wt-main", &repo, RuntimeMode::FullAccess, None).await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    let restricted_tid = start_thread(
        &env.host,
        "wt-restricted",
        &repo,
        RuntimeMode::ApprovalRequired,
        None,
    )
    .await;
    let restricted_token = live_token(&env.host, &env.fake, &restricted_tid).await;

    // 1. worktree.status reports branch, headSha, dirtyCount=2, aheadCount=1, behindCount=0, disk headroom.
    let status = goat_call(&env.mcp_url, &token, "worktree.status", json!({})).await;
    assert_eq!(status["status"], "ok", "{status}");
    let v = &status["value"];
    assert_eq!(v["threadId"], tid.as_str());
    assert_eq!(v["bound"], false);
    assert_eq!(v["managed"], false);
    assert_eq!(v["isRepo"], true);
    assert_eq!(v["branch"], "main");
    assert!(v["headSha"].as_str().is_some_and(|s| s.len() >= 40));
    assert_eq!(v["dirtyCount"], 2);
    assert_eq!(v["aheadCount"], 1);
    assert_eq!(v["behindCount"], 0);
    assert!(v["disk"]["availableBytes"].as_u64().unwrap_or(0) > 0);
    assert!(v["disk"]["totalBytes"].as_u64().unwrap_or(0) > 0);

    // Foreign thread read is refused.
    let foreign = goat_call(
        &env.mcp_url,
        &token,
        "worktree.status",
        json!({ "threadId": restricted_tid }),
    )
    .await;
    assert_eq!(foreign["status"], "error");
    assert_eq!(foreign["error"]["reason"], "not_your_child");

    // 2. worktree.handoff requires FullAccess.
    let denied = goat_call(
        &env.mcp_url,
        &restricted_token,
        "worktree.handoff",
        json!({
            "branch": "feat/nope",
            "startFromOrigin": false,
            "clientRequestId": "handoff-denied"
        }),
    )
    .await;
    assert_eq!(denied["status"], "error");
    assert_eq!(denied["error"]["reason"], "not_allowed");

    // Invalid branch name is rejected cleanly.
    let bad_branch = goat_call(
        &env.mcp_url,
        &token,
        "worktree.handoff",
        json!({
            "branch": "bad..branch",
            "startFromOrigin": false,
            "clientRequestId": "handoff-bad-branch"
        }),
    )
    .await;
    assert_eq!(bad_branch["status"], "error");
    assert_eq!(bad_branch["error"]["reason"], "invalid_branch");

    // 3. Real worktree.handoff creates a GOAT-managed worktree and binds the thread.
    let handoff_args = json!({
        "branch": "feat/part5-handoff",
        "startFromOrigin": false,
        "clientRequestId": "handoff-key-1"
    });
    let handed = goat_call(
        &env.mcp_url,
        &token,
        "worktree.handoff",
        handoff_args.clone(),
    )
    .await;
    assert_eq!(handed["status"], "ok", "{handed}");
    let wt_path = handed["value"]["worktreePath"].as_str().unwrap().to_owned();
    assert!(
        Path::new(&wt_path).is_dir(),
        "worktree folder must exist: {wt_path}"
    );
    assert_eq!(handed["value"]["branch"], "feat/part5-handoff");
    assert_eq!(handed["value"]["managed"], true);
    assert_eq!(handed["value"]["bound"], true);

    // 4. Subsequent worktree.status reflects the new managed worktree binding.
    let after = goat_call(&env.mcp_url, &token, "worktree.status", json!({})).await;
    assert_eq!(after["status"], "ok", "{after}");
    assert_eq!(after["value"]["bound"], true);
    assert_eq!(after["value"]["managed"], true);
    assert_eq!(after["value"]["worktreePath"], wt_path);
    assert_eq!(after["value"]["branch"], "feat/part5-handoff");
    assert_eq!(after["value"]["dirtyCount"], 0);

    // 5. Idempotent replay with identical clientRequestId + args returns the exact same OK response.
    let replay = goat_call(&env.mcp_url, &token, "worktree.handoff", handoff_args).await;
    assert_eq!(replay, handed);

    // Different args with the same clientRequestId -> idempotency_mismatch.
    let mismatch = goat_call(
        &env.mcp_url,
        &token,
        "worktree.handoff",
        json!({
            "branch": "feat/other",
            "startFromOrigin": false,
            "clientRequestId": "handoff-key-1"
        }),
    )
    .await;
    assert_eq!(mismatch["status"], "error");
    assert_eq!(mismatch["error"]["reason"], "idempotency_mismatch");

    // A second handoff with a new clientRequestId refuses as already_bound.
    let second = goat_call(
        &env.mcp_url,
        &token,
        "worktree.handoff",
        json!({
            "branch": "feat/second",
            "startFromOrigin": false,
            "clientRequestId": "handoff-key-2"
        }),
    )
    .await;
    assert_eq!(second["status"], "error");
    assert_eq!(second["error"]["reason"], "already_bound");

    env.shutdown().await;
}

#[tokio::test]
async fn project_clone_validates_urls_and_clones_plus_registers_real_repo() {
    // Unit-level URL and owner/repo normalization checks.
    let normalized = validate_and_normalize_repository("acme-org/my_repo.rs").unwrap();
    assert_eq!(
        normalized.clone_url,
        "https://github.com/acme-org/my_repo.rs.git"
    );
    assert_eq!(normalized.repo_name, "my_repo.rs");

    let ssh_scp = validate_and_normalize_repository("git@github.com:acme/goat.git").unwrap();
    assert_eq!(ssh_scp.clone_url, "git@github.com:acme/goat.git");
    assert_eq!(ssh_scp.repo_name, "goat");

    for bad_repo in [
        "",
        "   ",
        "file:///tmp/repo",
        "file:/tmp/repo",
        "ext::sh -c id",
        "fd::1",
        "git::https://example.com/a/b.git",
        "--upload-pack=sh -c id",
        "-c core.sshCommand=id",
        "../escape",
        "acme/..",
        "../repo",
        "/etc/passwd",
        "https://github.com/acme/../secret",
        "ftp://example.com/a/b.git",
        "acme/repo with space",
        "acme/repo\nnewline",
    ] {
        assert!(
            validate_and_normalize_repository(bad_repo).is_err(),
            "malicious repository must be rejected: {bad_repo:?}"
        );
    }

    for bad_target in [
        "",
        "relative/path",
        "/tmp/../etc/escape",
        "-/tmp/opt",
        "/tmp/a\0b",
    ] {
        assert!(
            validate_target_dir(bad_target).is_err(),
            "unsafe targetDir must be rejected: {bad_target:?}"
        );
    }

    // End-to-end clone over loopback HTTP + project registration + project.delete checks.
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let seed = base.join("seed");
    let bare = base.join("sample.git");
    let clone_dest = base.join("cloned/my-sample");

    init_repo(&seed);
    run_git(
        &base,
        &[
            "clone",
            "--bare",
            "-q",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let (http_repo_url, http_task) = start_local_git_http_server(bare).await;

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread(
        &env.host,
        "clone-caller",
        &base,
        RuntimeMode::FullAccess,
        None,
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    // Router rejects malicious URLs before hitting clone_repository.
    for bad in [
        "file:///tmp/repo",
        "ext::sh -c id",
        "--upload-pack=sh",
        "../escape",
    ] {
        let rejected = goat_call(
            &env.mcp_url,
            &token,
            "project.clone",
            json!({
                "repository": bad,
                "targetDir": clone_dest.display().to_string(),
                "clientRequestId": format!("bad-{bad}")
            }),
        )
        .await;
        assert_eq!(rejected["status"], "error", "expected reject for {bad}");
        assert_eq!(rejected["error"]["reason"], "invalid_params");
    }

    // Real clone + registration succeeds.
    let cloned = goat_call(
        &env.mcp_url,
        &token,
        "project.clone",
        json!({
            "repository": http_repo_url,
            "targetDir": clone_dest.display().to_string(),
            "title": "Sample Cloned Repo",
            "clientRequestId": "clone-ok-1"
        }),
    )
    .await;
    assert_eq!(cloned["status"], "ok", "{cloned}");
    assert_eq!(
        std::fs::read_to_string(clone_dest.join("README.md")).unwrap(),
        "line 1\nline 2\n"
    );
    let project_id = cloned["value"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(cloned["value"]["project"]["title"], "Sample Cloned Repo");
    assert_eq!(
        cloned["value"]["workspaceRoot"],
        clone_dest.display().to_string()
    );

    // Reconcile via project.list confirms the project is registered in Host.
    let list = goat_call(&env.mcp_url, &token, "project.list", json!({})).await;
    assert_eq!(list["status"], "ok", "{list}");
    assert!(
        list["value"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == project_id),
        "cloned project should appear in project.list: {list}"
    );

    // project.delete with confirm: false is refused.
    let unconfirmed = goat_call(
        &env.mcp_url,
        &token,
        "project.delete",
        json!({
            "projectId": project_id,
            "confirm": false,
            "clientRequestId": "del-no-confirm"
        }),
    )
    .await;
    assert_eq!(unconfirmed["status"], "error");
    assert_eq!(unconfirmed["error"]["reason"], "invalid_params");

    // Start an active running thread in this project -> project.delete MUST refuse with project_has_active_runs!
    let active_tid = start_thread(
        &env.host,
        "proj-active-thread",
        &clone_dest,
        RuntimeMode::FullAccess,
        Some(ProjectId::new(&project_id)),
    )
    .await;
    let _active_token = live_token(&env.host, &env.fake, &active_tid).await;

    let blocked = goat_call(
        &env.mcp_url,
        &token,
        "project.delete",
        json!({
            "projectId": project_id,
            "confirm": true,
            "clientRequestId": "del-while-active"
        }),
    )
    .await;
    assert_eq!(blocked["status"], "error", "{blocked}");
    assert_eq!(blocked["error"]["code"], "failed_precondition");
    assert_eq!(blocked["error"]["reason"], "project_has_active_runs");
    assert!(
        blocked["error"]["details"]["activeThreadIds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == active_tid.as_str()),
        "details must list active thread id: {blocked}"
    );

    // Stop the active thread and wait for it to settle idle, then delete succeeds cleanly!
    env.host
        .command(ClientFrame::StopThread {
            req_id: "stop-active".into(),
            client_request_id: "stop-active-key".into(),
            thread_id: active_tid.clone(),
        })
        .await
        .unwrap();
    let deadline = Instant::now();
    loop {
        let card = env.host.store().card(&active_tid).unwrap();
        if card.active_run_id.is_none()
            && !matches!(
                card.status,
                ThreadStatus::Running | ThreadStatus::Queued | ThreadStatus::NeedsYou
            )
        {
            break;
        }
        assert!(
            deadline.elapsed() < Duration::from_secs(10),
            "thread did not stop"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let deleted = goat_call(
        &env.mcp_url,
        &token,
        "project.delete",
        json!({
            "projectId": project_id,
            "confirm": true,
            "clientRequestId": "del-idle-ok"
        }),
    )
    .await;
    assert_eq!(deleted["status"], "ok", "{deleted}");
    assert_eq!(deleted["value"]["deleted"], true);
    assert_eq!(deleted["value"]["filesPreservedOnDisk"], true);

    // Verify deregistered from project.list, while files on disk remain completely intact!
    let list_after = goat_call(&env.mcp_url, &token, "project.list", json!({})).await;
    assert!(
        !list_after["value"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == project_id),
        "deleted project must not appear in project.list"
    );
    assert!(
        clone_dest.join("README.md").is_file(),
        "project.delete must never delete repository files on disk"
    );

    http_task.abort();
    env.shutdown().await;
}

#[tokio::test]
async fn thread_diff_returns_structured_stats_bounded_patch_and_enforces_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    // Modify tracked file and add an untracked file.
    std::fs::write(
        repo.join("README.md"),
        "line 1\nline 2 edited\nline 3 added\n",
    )
    .unwrap();
    std::fs::write(repo.join("notes.txt"), "hello world\nsecond line\n").unwrap();

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread(
        &env.host,
        "diff-owner",
        &repo,
        RuntimeMode::FullAccess,
        None,
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    let other_tid = start_thread(
        &env.host,
        "diff-other",
        &repo,
        RuntimeMode::FullAccess,
        None,
    )
    .await;
    let _other_token = live_token(&env.host, &env.fake, &other_tid).await;

    let diff = goat_call(
        &env.mcp_url,
        &token,
        "thread.diff",
        json!({ "includePatch": true }),
    )
    .await;
    assert_eq!(diff["status"], "ok", "{diff}");
    let v = &diff["value"];
    assert_eq!(v["threadId"], tid.as_str());
    assert_eq!(v["mode"], "working_tree");
    assert_eq!(v["truncated"], false);
    let files = v["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{files:?}");

    let readme = files.iter().find(|f| f["path"] == "README.md").unwrap();
    assert_eq!(readme["status"], "modified");
    assert_eq!(readme["additions"], 2);
    assert_eq!(readme["deletions"], 1);

    let notes = files.iter().find(|f| f["path"] == "notes.txt").unwrap();
    assert_eq!(notes["status"], "untracked");
    assert_eq!(notes["additions"], 2);
    assert_eq!(notes["deletions"], 0);

    assert_eq!(v["totalAdditions"], 4);
    assert_eq!(v["totalDeletions"], 1);
    let patch = v["patch"].as_str().unwrap();
    assert!(patch.contains("line 2 edited"), "{patch}");
    assert!(patch.contains("+hello world"), "{patch}");

    // includePatch: false returns null patch.
    let no_patch = goat_call(
        &env.mcp_url,
        &token,
        "thread.diff",
        json!({ "includePatch": false }),
    )
    .await;
    assert_eq!(no_patch["status"], "ok");
    assert!(no_patch["value"]["patch"].is_null());
    assert_eq!(no_patch["value"]["truncated"], false);

    // Tight maxPatchBytes truncates cleanly.
    let bounded = goat_call(
        &env.mcp_url,
        &token,
        "thread.diff",
        json!({ "includePatch": true, "maxPatchBytes": 48 }),
    )
    .await;
    assert_eq!(bounded["status"], "ok", "{bounded}");
    assert_eq!(bounded["value"]["truncated"], true);
    assert!(
        bounded["value"]["patch"]
            .as_str()
            .unwrap()
            .contains("[truncated]")
    );

    // Unauthorized foreign thread is refused.
    let denied = goat_call(
        &env.mcp_url,
        &token,
        "thread.diff",
        json!({ "threadId": other_tid }),
    )
    .await;
    assert_eq!(denied["status"], "error");
    assert_eq!(denied["error"]["reason"], "not_your_child");

    env.shutdown().await;
}

#[tokio::test]
async fn queue_promote_to_steer_promotes_pending_input_and_rejects_unknown_id() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread(
        &env.host,
        "steer-thread",
        &repo,
        RuntimeMode::FullAccess,
        None,
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    // Queue a follow-up input while the thread's initial run is active.
    let queued_reply = env
        .host
        .command(ClientFrame::SendInput {
            req_id: "q-1".into(),
            client_request_id: "queue-followup-1".into(),
            thread_id: tid.clone(),
            text: "Steer immediately with new constraint".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let queued_id: InputId = queued_reply.input_id.expect("queued inputId");

    // Verify queue.list sees the pending queued run.
    let listed = goat_call(&env.mcp_url, &token, "queue.list", json!({})).await;
    assert_eq!(listed["status"], "ok", "{listed}");
    assert!(
        listed["value"]["queuedRuns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["inputId"] == queued_id.as_str()),
        "queued input should be listed: {listed}"
    );

    // Unknown queuedRunId returns NotFound.
    let missing = goat_call(
        &env.mcp_url,
        &token,
        "queue.promote_to_steer",
        json!({
            "queuedRunId": "inp_does_not_exist",
            "clientRequestId": "promote-missing"
        }),
    )
    .await;
    assert_eq!(missing["status"], "error", "{missing}");
    assert_eq!(missing["error"]["code"], "not_found");

    // Promote the queued input to steer!
    let promoted = goat_call(
        &env.mcp_url,
        &token,
        "queue.promote_to_steer",
        json!({
            "queuedRunId": queued_id,
            "clientRequestId": "promote-ok-1"
        }),
    )
    .await;
    assert_eq!(promoted["status"], "ok", "{promoted}");
    assert_eq!(promoted["value"]["promoted"], true);
    assert_eq!(promoted["value"]["threadId"], tid.as_str());
    assert_eq!(promoted["value"]["queuedRunId"], queued_id.as_str());
    assert_eq!(promoted["value"]["mode"], "steer");
    assert_eq!(promoted["value"]["remainingQueued"], 0);

    // Verify the engine actually received a Steer call for that text.
    let steered = env.fake.calls().into_iter().any(|c| match c {
        FakeCall::Steer {
            thread_id, texts, ..
        } => {
            thread_id == tid
                && texts
                    .iter()
                    .any(|t| t.contains("Steer immediately with new constraint"))
        }
        _ => false,
    });
    assert!(steered, "FakeEngine should have received Steer call");

    env.shutdown().await;
}
