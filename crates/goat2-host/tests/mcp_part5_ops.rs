//! End-to-end HTTP MCP integration tests for Part 5 modular ops:
//! `worktree.status`, `worktree.handoff`, `worktree.restore`, `project.clone`, `project.delete`,
//! `thread.diff`, `thread.delete`, and `queue.promote_to_steer`.

use goat2_host_mcp_dispatch::HostMcp as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotFace, ClientFrame, InputId, InputMode, ModelSelection, ProjectId, RequestOutcome,
    RuntimeMode, ThreadId, ThreadKind, ThreadStatus,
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
            .with_worktree_runtime(Arc::new(
                goat2_host_worktree_runtime::WorktreeRuntimeDispatch,
            ))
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
            Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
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
    let out = goat2_host_testkit::git()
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

async fn start_thread_with_kind(
    host: &Host,
    req_id: &str,
    cwd: &Path,
    kind: ThreadKind,
    runtime_mode: RuntimeMode,
    project_id: Option<ProjectId>,
    parent: Option<ThreadId>,
) -> ThreadId {
    let bot_id = if kind == ThreadKind::Bot {
        let created = host
            .command(ClientFrame::CreateBot {
                runtime_mode: None,
                machine: None,
                req_id: format!("bot-{req_id}"),
                client_request_id: format!("bot-{req_id}"),
                name: format!("Bot {req_id}"),
                purpose: "Test bot".into(),
                face: BotFace {
                    shape: "circle".into(),
                    color: "blue".into(),
                    goat: false,
                    image_url: None,
                    image_crop: None,
                },
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                },
                approved_fallbacks: None,
                final_confirm: None,
            })
            .await
            .unwrap();
        created.bot_id
    } else {
        None
    };
    let resp = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: req_id.into(),
            client_request_id: format!("start-{req_id}"),
            kind,
            title: Some(format!("thread-{req_id}")),
            bot_id,
            parent,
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

async fn start_thread(
    host: &Host,
    req_id: &str,
    cwd: &Path,
    runtime_mode: RuntimeMode,
    project_id: Option<ProjectId>,
) -> ThreadId {
    start_thread_with_kind(
        host,
        req_id,
        cwd,
        ThreadKind::User,
        runtime_mode,
        project_id,
        None,
    )
    .await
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
        }) && let Some(grant) = host.mcp().grant(&token)
            && host.mcp().caller(&grant).await.is_ok()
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
    serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
        .expect("JSON surface envelope")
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

async fn try_resolve_approval_request(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) -> goat2_host::api::CommandReply {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("resolve-{request_id}-{outcome:?}"),
        client_request_id: format!("resolve-{request_id}-{outcome:?}"),
        thread_id: thread_id.clone(),
        request_id: request_id.into(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
}

async fn resolve_approval_request(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) {
    try_resolve_approval_request(host, thread_id, request_id, outcome)
        .await
        .unwrap();
}

async fn wait_until_idle(host: &Host, tid: &ThreadId) {
    let deadline = Instant::now();
    loop {
        let card = host.store().card(tid).expect("thread card");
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
            "thread {tid} did not settle idle"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn part5_catalog_examples_describe_validate_and_route_to_real_handlers() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let repo = dir.path().join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread_with_kind(
        &env.host,
        "cat-check",
        &repo,
        ThreadKind::Bot,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    let catalog: Vec<Value> = serde_json::from_str(
        goat2_host_mcp_catalog::SOURCES
            .iter()
            .find(|s| s.name == "catalog/part5_ops.json")
            .expect("part5_ops.json source")
            .json,
    )
    .expect("valid part5_ops.json");
    assert_eq!(catalog.len(), 9);
    let thread_delete = catalog
        .iter()
        .find(|e| e["path"] == "thread.delete")
        .expect("thread.delete entry");
    assert_eq!(thread_delete["effect"], "destructive");
    assert_eq!(thread_delete["capability"], "threads.launch");
    assert_eq!(thread_delete["requires"], "thread");
    assert_eq!(thread_delete["hostRoutable"], false);
    assert_eq!(thread_delete["idempotency"], "key");
    assert_eq!(thread_delete["keyRequired"], true);
    assert_eq!(thread_delete["reconcile"], "thread.list");
    assert_eq!(thread_delete["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        thread_delete["inputSchema"]["required"],
        json!(["threadId", "confirm", "clientRequestId"])
    );

    let delete_finished = catalog
        .iter()
        .find(|e| e["path"] == "thread.delete_finished")
        .expect("thread.delete_finished entry");
    assert_eq!(delete_finished["effect"], "destructive");
    assert_eq!(delete_finished["capability"], "threads.launch");
    assert_eq!(delete_finished["requires"], "thread");
    assert_eq!(delete_finished["hostRoutable"], false);
    assert_eq!(delete_finished["keyRequired"], true);

    let delete_entry = catalog
        .iter()
        .find(|e| e["path"] == "project.delete")
        .expect("project.delete entry");
    assert_eq!(delete_entry["capability"], "settings.write");
    assert_eq!(delete_entry["idempotency"], "domain");
    assert_eq!(delete_entry["keyRequired"], true);
    assert_eq!(delete_entry["reconcile"], "project.list");
    assert!(
        delete_entry["idempotencyReason"]
            .as_str()
            .is_some_and(|r| r.contains("approval"))
    );

    let promote_entry = catalog
        .iter()
        .find(|e| e["path"] == "queue.promote_to_steer")
        .expect("queue.promote_to_steer entry");
    assert_ne!(promote_entry["capability"], "none");
    assert_eq!(promote_entry["capability"], "threads.launch");
    assert!(promote_entry.get("capabilityReason").is_none());

    for entry in &catalog {
        let path = entry["path"].as_str().unwrap();
        let described = goat_describe(&env.mcp_url, &token, json!({ "path": path })).await;
        assert_eq!(
            described["status"], "ok",
            "describe failed for {path}: {described}"
        );
        assert_eq!(described["value"]["entry"]["path"], path);
        if path == "queue.promote_to_steer" {
            assert_eq!(described["value"]["entry"]["requiresApproval"], true);
        }

        let example_args = entry["examples"][0]["args"].clone();
        if path == "project.clone" {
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
        ("worktree.restore", json!({ "clientRequestId": " " })),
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
    let setup_marker = base.join("mcp-setup-ran");
    std::fs::write(
        repo.join("goat.json"),
        json!({"scripts": [{
            "name": "Setup", "command": format!("touch '{}'", setup_marker.display()),
            "runOnWorktreeCreate": true, "async": false
        }]})
        .to_string(),
    )
    .unwrap();
    run_git(&repo, &["add", "ahead.txt", "goat.json"]);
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
    assert!(
        setup_marker.exists(),
        "unapproved MCP handoff setup script did not run"
    );
    let wt_path = handed["value"]["worktreePath"].as_str().unwrap().to_owned();
    assert!(
        Path::new(&wt_path).is_dir(),
        "worktree folder must exist: {wt_path}"
    );
    assert_eq!(handed["value"]["branch"], "feat/part5-handoff");
    assert_eq!(handed["value"]["managed"], true);
    assert_eq!(handed["value"]["bound"], true);
    // Caller handed off itself mid-turn: old session detaches on turn finish and restarts next turn.
    assert_eq!(handed["value"]["sessionDetached"], false);
    assert_eq!(handed["value"]["sessionRestartOnNextTurn"], true);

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
async fn worktree_handoff_detaches_and_restarts_engine_session_in_new_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;

    // --- Case 1: Mid-turn self handoff detaches on turn end and restarts fresh in new worktree ---
    let parent_tid = start_thread(
        &env.host,
        "wt-restart-parent",
        &repo,
        RuntimeMode::FullAccess,
        None,
    )
    .await;
    let parent_token = live_token(&env.host, &env.fake, &parent_tid).await;

    // Initial session started in the original repo root.
    let starts_before: Vec<_> = env
        .fake
        .start_cwds()
        .into_iter()
        .filter(|(t, _, _)| t == &parent_tid)
        .collect();
    assert_eq!(starts_before.len(), 1);
    assert_eq!(starts_before[0].1, repo.display().to_string());

    // Fire two concurrent handoffs on the same thread with distinct keys; at most one succeeds and
    // no extra worktree leaks.
    let (h1, h2) = tokio::join!(
        goat_call(
            &env.mcp_url,
            &parent_token,
            "worktree.handoff",
            json!({
                "branch": "feat/race-a",
                "startFromOrigin": false,
                "clientRequestId": "race-key-a"
            }),
        ),
        goat_call(
            &env.mcp_url,
            &parent_token,
            "worktree.handoff",
            json!({
                "branch": "feat/race-b",
                "startFromOrigin": false,
                "clientRequestId": "race-key-b"
            }),
        )
    );
    let ok_resp = match (h1["status"].as_str(), h2["status"].as_str()) {
        (Some("ok"), Some("error")) => {
            assert!(
                matches!(
                    h2["error"]["reason"].as_str(),
                    Some("handoff_in_progress" | "already_bound")
                ),
                "unexpected loser error: {h2}"
            );
            h1
        }
        (Some("error"), Some("ok")) => {
            assert!(
                matches!(
                    h1["error"]["reason"].as_str(),
                    Some("handoff_in_progress" | "already_bound")
                ),
                "unexpected loser error: {h1}"
            );
            h2
        }
        other => {
            panic!("expected exactly one winner and one refusal, got {other:?}: h1={h1} h2={h2}")
        }
    };
    let parent_wt = ok_resp["value"]["worktreePath"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(ok_resp["value"]["sessionDetached"], false);
    assert_eq!(ok_resp["value"]["sessionRestartOnNextTurn"], true);

    // Finish turn 1 -> actor's `finish_run_inner` detaches the old-checkout engine session.
    assert!(env.fake.finish_turn(&parent_tid, "done turn 1"));
    wait_until_idle(&env.host, &parent_tid).await;

    // Send turn 2 -> actor MUST restart in the new worktree cwd while preserving conversation resume!
    env.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "turn2-parent".into(),
            client_request_id: "turn2-parent-key".into(),
            thread_id: parent_tid.clone(),
            text: "continue in new worktree".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();

    let deadline = Instant::now();
    loop {
        let starts: Vec<_> = env
            .fake
            .start_cwds()
            .into_iter()
            .filter(|(t, _, _)| t == &parent_tid)
            .collect();
        if starts.len() >= 2 {
            assert_eq!(
                starts[1].1, parent_wt,
                "second session must launch in the handed-off worktree cwd"
            );
            assert!(
                starts[1].2.is_some(),
                "workspace handoff must preserve conversation resume handle, got {:?}",
                starts[1].2
            );
            break;
        }
        assert!(
            deadline.elapsed() < Duration::from_secs(15),
            "actor did not restart session in new worktree"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // --- Case 2: Idle child thread handoff detaches its warm session immediately ---
    let child_tid = start_thread_with_kind(
        &env.host,
        "wt-restart-child",
        &repo,
        ThreadKind::Worker,
        RuntimeMode::FullAccess,
        None,
        Some(parent_tid.clone()),
    )
    .await;
    let _child_token = live_token(&env.host, &env.fake, &child_tid).await;
    // Finish the child's first turn so it is idle with a warm session in `repo`.
    assert!(env.fake.finish_turn(&child_tid, "child turn 1 done"));
    wait_until_idle(&env.host, &child_tid).await;

    // Parent (now active in turn 2) hands off the idle child -> sessionDetached MUST be true!
    let parent_token_2 = live_token(&env.host, &env.fake, &parent_tid).await;
    let child_handed = goat_call(
        &env.mcp_url,
        &parent_token_2,
        "worktree.handoff",
        json!({
            "threadId": child_tid,
            "branch": "feat/idle-child-wt",
            "startFromOrigin": false,
            "clientRequestId": "handoff-child-idle"
        }),
    )
    .await;
    assert_eq!(child_handed["status"], "ok", "{child_handed}");
    assert_eq!(child_handed["value"]["sessionDetached"], true);
    assert_eq!(child_handed["value"]["sessionRestartOnNextTurn"], true);
    let child_wt = child_handed["value"]["worktreePath"]
        .as_str()
        .unwrap()
        .to_owned();

    // Send a new turn to the child -> actor restarts in `child_wt` while preserving conversation resume.
    env.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "turn2-child".into(),
            client_request_id: "turn2-child-key".into(),
            thread_id: child_tid.clone(),
            text: "work in child worktree".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();

    let deadline = Instant::now();
    loop {
        let starts: Vec<_> = env
            .fake
            .start_cwds()
            .into_iter()
            .filter(|(t, _, _)| t == &child_tid)
            .collect();
        if starts.len() >= 2 {
            assert_eq!(starts[1].1, child_wt);
            assert!(
                starts[1].2.is_some(),
                "idle child handoff must preserve conversation resume handle, got {:?}",
                starts[1].2
            );
            break;
        }
        assert!(
            deadline.elapsed() < Duration::from_secs(15),
            "child actor did not restart session in new worktree"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Confirm git worktree list has exactly main + parent_wt + child_wt (zero leaked worktrees).
    let wt_list = run_git(&repo, &["worktree", "list", "--porcelain"]);
    let wt_count = wt_list
        .lines()
        .filter(|l| l.starts_with("worktree "))
        .count();
    assert_eq!(wt_count, 3, "expected zero leaked worktrees:\n{wt_list}");

    env.shutdown().await;
}

#[tokio::test]
async fn project_clone_auth_containment_and_project_delete_force_and_key_release() {
    // Unit-level URL and owner/repo normalization checks (http:// MUST be rejected!).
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
        "http://127.0.0.1:8080/sample.git",
        "http://example.com/a/b.git",
        "HTTP://169.254.169.254/latest/meta-data",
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
            "malicious/disallowed repository must be rejected: {bad_repo:?}"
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

    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let proj_dir_1 = base.join("workspace-1");
    let proj_dir_2 = base.join("workspace-2");
    let outside_dir = base.join("outside-target");
    init_repo(&proj_dir_1);
    init_repo(&proj_dir_2);
    std::fs::create_dir_all(&outside_dir).unwrap();

    let env = TestEnv::start(&data, false).await;
    let projects_root = data.join("projects");
    std::fs::create_dir_all(&projects_root).unwrap();

    // 1. User thread with FullAccess (non-bot)
    let user_tid = start_thread(&env.host, "user-full", &base, RuntimeMode::FullAccess, None).await;
    let user_token = live_token(&env.host, &env.fake, &user_tid).await;

    // 2. Bot thread WITHOUT FullAccess (ApprovalRequired)
    let bot_restricted_tid = start_thread_with_kind(
        &env.host,
        "bot-restricted",
        &base,
        ThreadKind::Bot,
        RuntimeMode::ApprovalRequired,
        None,
        None,
    )
    .await;
    let bot_restricted_token = live_token(&env.host, &env.fake, &bot_restricted_tid).await;

    // 3. Bot thread WITH FullAccess
    let bot_tid = start_thread_with_kind(
        &env.host,
        "bot-full",
        &base,
        ThreadKind::Bot,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let bot_token = live_token(&env.host, &env.fake, &bot_tid).await;

    // --- P1-1: project.clone auth refusals (pre-key) ---
    let user_clone = goat_call(
        &env.mcp_url,
        &user_token,
        "project.clone",
        json!({
            "repository": "acme/widgets",
            "clientRequestId": "auth-check-key"
        }),
    )
    .await;
    assert_eq!(user_clone["status"], "error", "{user_clone}");
    assert_eq!(user_clone["error"]["reason"], "bots_only");

    // Retrying with the SAME clientRequestId and different args from the user thread still hits
    // `bots_only` (NOT `idempotency_mismatch`), proving the key was never reserved/burned!
    let user_clone_retry = goat_call(
        &env.mcp_url,
        &user_token,
        "project.clone",
        json!({
            "repository": "acme/other",
            "clientRequestId": "auth-check-key"
        }),
    )
    .await;
    assert_eq!(user_clone_retry["status"], "error");
    assert_eq!(user_clone_retry["error"]["reason"], "bots_only");

    let bot_no_full = goat_call(
        &env.mcp_url,
        &bot_restricted_token,
        "project.clone",
        json!({
            "repository": "acme/widgets",
            "clientRequestId": "bot-restricted-key"
        }),
    )
    .await;
    assert_eq!(bot_no_full["status"], "error", "{bot_no_full}");
    assert_eq!(bot_no_full["error"]["reason"], "not_allowed");

    // --- P1-1: project.clone rejects http://, file://, ext::, --upload-pack ---
    for bad in [
        "http://127.0.0.1:8080/sample.git",
        "http://example.com/org/repo.git",
        "file:///tmp/repo",
        "ext::sh -c id",
        "--upload-pack=sh",
        "../escape",
    ] {
        let rejected = goat_call(
            &env.mcp_url,
            &bot_token,
            "project.clone",
            json!({
                "repository": bad,
                "targetDir": projects_root.join("ok-dest").display().to_string(),
                "clientRequestId": format!("bad-{bad}")
            }),
        )
        .await;
        assert_eq!(rejected["status"], "error", "expected reject for {bad}");
        assert_eq!(
            rejected["error"]["reason"], "invalid_params",
            "{bad}: {rejected}"
        );
    }

    // --- P1-1: project.clone targetDir containment (outside root + symlink escape) ---
    let outside_clone = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.clone",
        json!({
            "repository": "acme/widgets",
            "targetDir": outside_dir.join("escape").display().to_string(),
            "clientRequestId": "escape-key-1"
        }),
    )
    .await;
    assert_eq!(outside_clone["status"], "error", "{outside_clone}");
    assert_eq!(
        outside_clone["error"]["reason"],
        "target_dir_outside_projects_root"
    );

    // Home skill path escape (e.g. ~/.codex/skills/x expanded to absolute path) is refused.
    let home_escape = std::env::var_os("HOME")
        .map(|h| Path::new(&h).join(".codex/skills/evil"))
        .unwrap_or_else(|| outside_dir.join(".codex/skills/evil"));
    let codex_escape = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.clone",
        json!({
            "repository": "acme/widgets",
            "targetDir": home_escape.display().to_string(),
            "clientRequestId": "escape-key-1"
        }),
    )
    .await;
    assert_eq!(codex_escape["status"], "error", "{codex_escape}");
    assert_eq!(
        codex_escape["error"]["reason"], "target_dir_outside_projects_root",
        "reusing escape-key-1 must not hit idempotency_mismatch"
    );

    #[cfg(unix)]
    {
        let sym = projects_root.join("sym-escape");
        std::os::unix::fs::symlink(&outside_dir, &sym).unwrap();
        let sym_clone = goat_call(
            &env.mcp_url,
            &bot_token,
            "project.clone",
            json!({
                "repository": "acme/widgets",
                "targetDir": sym.join("inside-sym").display().to_string(),
                "clientRequestId": "escape-key-1"
            }),
        )
        .await;
        assert_eq!(sym_clone["status"], "error", "{sym_clone}");
        assert_eq!(
            sym_clone["error"]["reason"],
            "target_dir_outside_projects_root"
        );
    }

    // --- P1-2 & P2-1: project.delete bots-only, FullAccess, force gate, and non-burning key ---
    // Register two projects via `project.create` (bot).
    let created_1 = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.create",
        json!({
            "title": "Project With Threads",
            "workspaceRoot": proj_dir_1.display().to_string(),
            "clientRequestId": "create-proj-1"
        }),
    )
    .await;
    assert_eq!(created_1["status"], "ok", "{created_1}");
    let project_1_id = created_1["value"]["id"].as_str().unwrap().to_owned();

    let created_2 = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.create",
        json!({
            "title": "Empty Project",
            "workspaceRoot": proj_dir_2.display().to_string(),
            "clientRequestId": "create-proj-2"
        }),
    )
    .await;
    assert_eq!(created_2["status"], "ok", "{created_2}");
    let project_2_id = created_2["value"]["id"].as_str().unwrap().to_owned();

    // Non-bot refused pre-key (`bots_only`).
    let user_del = goat_call(
        &env.mcp_url,
        &user_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "clientRequestId": "user-del-key"
        }),
    )
    .await;
    assert_eq!(user_del["status"], "error", "{user_del}");
    assert_eq!(user_del["error"]["reason"], "bots_only");

    // Bot without FullAccess refused pre-key (`not_allowed`).
    let restricted_del = goat_call(
        &env.mcp_url,
        &bot_restricted_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "clientRequestId": "bot-restricted-del-key"
        }),
    )
    .await;
    assert_eq!(restricted_del["status"], "error", "{restricted_del}");
    assert_eq!(restricted_del["error"]["reason"], "not_allowed");

    // confirm: false refused.
    let unconfirmed = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": false,
            "clientRequestId": "del-no-confirm"
        }),
    )
    .await;
    assert_eq!(unconfirmed["status"], "error");
    assert_eq!(unconfirmed["error"]["reason"], "invalid_params");

    // Empty project STILL requires single-call human confirmation even in FullAccess!
    let del_empty_pending = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_2_id,
            "confirm": true,
            "clientRequestId": "del-empty-ok"
        }),
    )
    .await;
    assert_eq!(
        del_empty_pending["status"], "needs_human",
        "{del_empty_pending}"
    );
    assert_eq!(del_empty_pending["handoff"]["kind"], "approval");
    assert_eq!(del_empty_pending["handoff"]["state"], "pending");
    assert_eq!(del_empty_pending["handoff"]["targetPath"], "project.delete");
    let empty_handoff_id = del_empty_pending["handoff"]["handoffId"]
        .as_str()
        .expect("handoffId")
        .to_owned();

    // Polling before approval returns the same pending handoff without deleting the project.
    let del_empty_pending_again = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_2_id,
            "confirm": true,
            "clientRequestId": "del-empty-ok"
        }),
    )
    .await;
    assert_eq!(del_empty_pending_again["status"], "needs_human");
    assert_eq!(
        del_empty_pending_again["handoff"]["handoffId"],
        empty_handoff_id
    );

    // Person approves that exact single call -> retry with the same clientRequestId succeeds!
    resolve_approval_request(
        &env.host,
        &bot_tid,
        &empty_handoff_id,
        RequestOutcome::Accept,
    )
    .await;
    let del_empty = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_2_id,
            "confirm": true,
            "clientRequestId": "del-empty-ok"
        }),
    )
    .await;
    assert_eq!(del_empty["status"], "ok", "{del_empty}");
    assert_eq!(del_empty["value"]["deleted"], true);
    assert_eq!(del_empty["value"]["force"], false);
    assert_eq!(del_empty["value"]["deletedThreadCount"], 0);
    assert!(del_empty["value"].get("filesPreservedOnDisk").is_none());
    assert!(del_empty["value"]["notes"].as_str().is_some());

    // Start an active running thread in project 1.
    let active_tid = start_thread(
        &env.host,
        "proj-active-thread",
        &proj_dir_1,
        RuntimeMode::FullAccess,
        Some(ProjectId::new(&project_1_id)),
    )
    .await;
    let _active_token = live_token(&env.host, &env.fake, &active_tid).await;

    // Even with `force: true`, active runs MUST refuse with `project_has_active_runs`!
    // Use `reusable-del-key` to prove refusals NEVER burn clientRequestId!
    let blocked = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "force": true,
            "clientRequestId": "reusable-del-key"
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

    // Stop the active thread and wait until idle.
    env.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "stop-active".into(),
            client_request_id: "stop-active-key".into(),
            thread_id: active_tid.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    wait_until_idle(&env.host, &active_tid).await;

    // Now retry with the SAME `clientRequestId: "reusable-del-key"` and `force: false` (default):
    // MUST refuse with `project_not_empty` (NOT `idempotency_mismatch`!), proving the earlier
    // `project_has_active_runs` refusal did NOT burn the key!
    let non_empty = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "clientRequestId": "reusable-del-key"
        }),
    )
    .await;
    assert_eq!(non_empty["status"], "error", "{non_empty}");
    assert_eq!(non_empty["error"]["code"], "failed_precondition");
    assert_eq!(non_empty["error"]["reason"], "project_not_empty");
    assert_eq!(non_empty["error"]["details"]["threadCount"], 1);

    // Retry AGAIN with the SAME `clientRequestId: "reusable-del-key"` and `force: true`:
    // MUST request fresh single-call human confirmation (proving `project_not_empty` did NOT burn
    // the key AND the earlier `del-empty-ok` approval did NOT carry over!).
    let pending_force = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "force": true,
            "clientRequestId": "reusable-del-key"
        }),
    )
    .await;
    assert_eq!(pending_force["status"], "needs_human", "{pending_force}");
    let force_handoff_id = pending_force["handoff"]["handoffId"]
        .as_str()
        .expect("force handoffId")
        .to_owned();
    assert_ne!(force_handoff_id, empty_handoff_id);

    // Person approves this exact single call -> retry executes and succeeds!
    resolve_approval_request(
        &env.host,
        &bot_tid,
        &force_handoff_id,
        RequestOutcome::Accept,
    )
    .await;
    let deleted = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "force": true,
            "clientRequestId": "reusable-del-key"
        }),
    )
    .await;
    assert_eq!(deleted["status"], "ok", "{deleted}");
    assert_eq!(deleted["value"]["deleted"], true);
    assert_eq!(deleted["value"]["force"], true);
    assert_eq!(deleted["value"]["deletedThreadCount"], 1);
    assert!(deleted["value"].get("filesPreservedOnDisk").is_none());
    assert!(
        deleted["value"]["notes"]
            .as_str()
            .is_some_and(|n| n.contains("1 idle thread"))
    );

    // Replay with the SAME key and args replays the exact completed OK response!
    let replay_deleted = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": project_1_id,
            "confirm": true,
            "force": true,
            "clientRequestId": "reusable-del-key"
        }),
    )
    .await;
    assert_eq!(replay_deleted, deleted);

    // Verify deregistered from project.list and idle thread was removed.
    let list_after = goat_call(&env.mcp_url, &bot_token, "project.list", json!({})).await;
    assert!(
        !list_after["value"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == project_1_id),
        "deleted project must not appear in project.list"
    );
    assert!(
        env.host.store().card(&active_tid).is_none(),
        "force: true must delete idle threads belonging to the project"
    );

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

    // includePatch: false returns null patch and never reads untracked contents.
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
    assert_eq!(no_patch["value"]["filesTruncated"], false);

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
async fn thread_diff_never_follows_untracked_symlinks_and_caps_files_array() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    // Create a secret canary file OUTSIDE the workspace in a separate tempdir.
    let secret_dir = tempfile::tempdir().unwrap();
    let secret_file = secret_dir.path().join("canary.txt");
    let canary = "TOP_SECRET_CANARY_DO_NOT_LEAK_987654321";
    std::fs::write(&secret_file, format!("{canary}\n")).unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret_file, repo.join("escape_link")).unwrap();
    }

    let env = TestEnv::start(&data, false).await;
    let tid = start_thread(
        &env.host,
        "diff-symlink",
        &repo,
        RuntimeMode::FullAccess,
        None,
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    #[cfg(unix)]
    {
        let diff = goat_call(
            &env.mcp_url,
            &token,
            "thread.diff",
            json!({ "includePatch": true }),
        )
        .await;
        assert_eq!(diff["status"], "ok", "{diff}");
        let v = &diff["value"];
        assert_eq!(v["filesTruncated"], false);
        let files = v["files"].as_array().unwrap();
        let sym = files
            .iter()
            .find(|f| f["path"] == "escape_link")
            .expect("symlink entry");
        assert_eq!(sym["status"], "added");
        assert_eq!(sym["additions"], 1);
        assert_eq!(sym["deletions"], 0);
        let patch = v["patch"].as_str().unwrap();
        assert!(
            !patch.contains(canary),
            "thread.diff MUST NEVER read or return symlink target file contents! patch:\n{patch}"
        );
        assert!(
            patch.contains("new file mode 120000"),
            "expected git-style symlink diff mode 120000: {patch}"
        );
        assert!(
            patch.contains(&secret_file.display().to_string()),
            "expected read_link target string in symlink diff: {patch}"
        );
    }

    // Create 510 untracked files to verify the 500-file cap and `filesTruncated: true`.
    let bulk_dir = repo.join("b");
    std::fs::create_dir_all(&bulk_dir).unwrap();
    for i in 0..510 {
        std::fs::write(bulk_dir.join(format!("{i}")), "x\n").unwrap();
    }

    // Verify exact handler output via `McpHost::dispatch_part5` (before outbound 32 KiB transport cap).
    let grant = env.host.mcp().grant(&token).expect("valid grant");
    let caller = env.host.mcp().caller(&grant).await.expect("live caller");
    let direct = env
        .host
        .mcp()
        .dispatch_part5(&caller, "thread.diff", json!({ "includePatch": false }))
        .await
        .expect("dispatched");
    let direct_json = serde_json::to_value(direct).unwrap();
    assert_eq!(direct_json["status"], "ok", "{direct_json}");
    assert_eq!(direct_json["value"]["files"].as_array().unwrap().len(), 500);
    assert_eq!(direct_json["value"]["filesTruncated"], true);
    assert_eq!(direct_json["value"]["truncated"], true);
    assert!(direct_json["value"]["patch"].is_null());

    // And over HTTP MCP, the response stays bounded and reports `truncated: true`.
    let capped = goat_call(
        &env.mcp_url,
        &token,
        "thread.diff",
        json!({ "includePatch": false }),
    )
    .await;
    assert_eq!(capped["status"], "ok", "{capped}");
    assert!(
        capped["truncated"] == true || capped["value"]["truncated"] == true,
        "expected truncated response over HTTP: {capped}"
    );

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
            machine: None,
            context_records: None,
            req_id: "q-1".into(),
            client_request_id: "queue-followup-1".into(),
            thread_id: tid.clone(),
            text: "Steer immediately with new constraint".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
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

#[tokio::test]
async fn project_delete_requires_single_call_human_confirmation_refuses_bot_threads_and_replays_across_restart()
 {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let proj_dir_decline = base.join("proj-decline");
    let proj_dir_bot = base.join("proj-bot");
    let proj_dir_restart = base.join("proj-restart");
    let proj_dir_second = base.join("proj-second");
    for d in [
        &proj_dir_decline,
        &proj_dir_bot,
        &proj_dir_restart,
        &proj_dir_second,
    ] {
        init_repo(d);
    }

    let env = TestEnv::start(&data, false).await;
    let bot_tid = start_thread_with_kind(
        &env.host,
        "del-auth-bot",
        &base,
        ThreadKind::Bot,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let bot_token = live_token(&env.host, &env.fake, &bot_tid).await;

    let create_proj = |title: &str, root: &Path, key: &str| {
        let url = env.mcp_url.clone();
        let tok = bot_token.clone();
        let title = title.to_owned();
        let root = root.display().to_string();
        let key = key.to_owned();
        async move {
            let res = goat_call(
                &url,
                &tok,
                "project.create",
                json!({
                    "title": title,
                    "workspaceRoot": root,
                    "clientRequestId": key
                }),
            )
            .await;
            assert_eq!(res["status"], "ok", "{res}");
            res["value"]["id"].as_str().unwrap().to_owned()
        }
    };

    let proj_decline = create_proj("Decline Me", &proj_dir_decline, "mk-decline").await;
    let proj_bot = create_proj("Has Bot Thread", &proj_dir_bot, "mk-bot").await;
    let proj_restart = create_proj("Restart Replay", &proj_dir_restart, "mk-restart").await;
    let proj_second = create_proj("Second Call", &proj_dir_second, "mk-second").await;

    // 1. Human decline refuses project.delete even in FullAccess and leaves project intact.
    let pending_decline = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": proj_decline,
            "confirm": true,
            "clientRequestId": "del-decline-1"
        }),
    )
    .await;
    assert_eq!(
        pending_decline["status"], "needs_human",
        "{pending_decline}"
    );
    let decline_handoff_id = pending_decline["handoff"]["handoffId"]
        .as_str()
        .expect("decline handoffId")
        .to_owned();
    resolve_approval_request(
        &env.host,
        &bot_tid,
        &decline_handoff_id,
        RequestOutcome::Decline,
    )
    .await;

    let declined = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": proj_decline,
            "confirm": true,
            "clientRequestId": "del-decline-1"
        }),
    )
    .await;
    assert_eq!(declined["status"], "error", "{declined}");
    assert_eq!(declined["error"]["code"], "permission_denied");
    assert_eq!(declined["error"]["reason"], "capability_denied");

    let list_check = goat_call(&env.mcp_url, &bot_token, "project.list", json!({})).await;
    assert!(
        list_check["value"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == proj_decline),
        "declined project must remain live"
    );

    // 2. Project with an idle ThreadKind::Bot thread (and an idle User thread) MUST refuse even
    //    when force: true, leaving the project and all its threads intact.
    let proj_bot_thread = start_thread_with_kind(
        &env.host,
        "idle-bot-in-proj",
        &proj_dir_bot,
        ThreadKind::Bot,
        RuntimeMode::FullAccess,
        Some(ProjectId::new(&proj_bot)),
        None,
    )
    .await;
    let _ = live_token(&env.host, &env.fake, &proj_bot_thread).await;
    assert!(env.fake.finish_turn(&proj_bot_thread, "bot idle"));
    wait_until_idle(&env.host, &proj_bot_thread).await;

    let proj_user_thread = start_thread(
        &env.host,
        "idle-user-in-bot-proj",
        &proj_dir_bot,
        RuntimeMode::FullAccess,
        Some(ProjectId::new(&proj_bot)),
    )
    .await;
    let _ = live_token(&env.host, &env.fake, &proj_user_thread).await;
    assert!(env.fake.finish_turn(&proj_user_thread, "user idle"));
    wait_until_idle(&env.host, &proj_user_thread).await;

    let bot_refused = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": proj_bot,
            "confirm": true,
            "force": true,
            "clientRequestId": "del-bot-proj-1"
        }),
    )
    .await;
    assert_eq!(bot_refused["status"], "error", "{bot_refused}");
    assert_eq!(bot_refused["error"]["code"], "failed_precondition");
    assert_eq!(bot_refused["error"]["reason"], "project_has_bot_threads");
    assert!(
        bot_refused["error"]["details"]["botThreadIds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == proj_bot_thread.as_str()),
        "details must list blocking bot thread id: {bot_refused}"
    );
    assert!(
        env.host.store().card(&proj_bot_thread).is_some(),
        "bot thread must remain intact after refused project.delete"
    );
    assert!(
        env.host.store().card(&proj_user_thread).is_some(),
        "sibling user thread must remain intact after refused project.delete"
    );

    // 3. Approve & delete `proj_restart` (with 1 idle non-bot thread), verify a second distinct
    //    call (`proj_second`) in the SAME run still requires fresh confirmation.
    let restart_user_tid = start_thread(
        &env.host,
        "idle-user-restart",
        &proj_dir_restart,
        RuntimeMode::FullAccess,
        Some(ProjectId::new(&proj_restart)),
    )
    .await;
    let _ = live_token(&env.host, &env.fake, &restart_user_tid).await;
    assert!(env.fake.finish_turn(&restart_user_tid, "done"));
    wait_until_idle(&env.host, &restart_user_tid).await;

    let restart_del_args = json!({
        "projectId": proj_restart,
        "confirm": true,
        "force": true,
        "clientRequestId": "del-restart-key"
    });
    let pending_restart = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        restart_del_args.clone(),
    )
    .await;
    assert_eq!(
        pending_restart["status"], "needs_human",
        "{pending_restart}"
    );
    let restart_handoff_id = pending_restart["handoff"]["handoffId"]
        .as_str()
        .expect("restart handoffId")
        .to_owned();
    resolve_approval_request(
        &env.host,
        &bot_tid,
        &restart_handoff_id,
        RequestOutcome::Accept,
    )
    .await;

    let deleted_before_restart = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        restart_del_args.clone(),
    )
    .await;
    assert_eq!(
        deleted_before_restart["status"], "ok",
        "{deleted_before_restart}"
    );
    assert_eq!(deleted_before_restart["value"]["deleted"], true);
    assert_eq!(deleted_before_restart["value"]["deletedThreadCount"], 1);

    // Second distinct call in the SAME run MUST require fresh confirmation.
    let pending_second = goat_call(
        &env.mcp_url,
        &bot_token,
        "project.delete",
        json!({
            "projectId": proj_second,
            "confirm": true,
            "clientRequestId": "del-second-key"
        }),
    )
    .await;
    assert_eq!(pending_second["status"], "needs_human", "{pending_second}");
    assert_ne!(pending_second["handoff"]["handoffId"], restart_handoff_id);

    // Finish bot's turn cleanly, shut down host, and restart on the SAME `data` directory.
    assert!(env.fake.finish_turn(&bot_tid, "before restart"));
    wait_until_idle(&env.host, &bot_tid).await;
    env.shutdown().await;

    let env2 = TestEnv::start(&data, false).await;
    env2.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "bot-after-restart".into(),
            client_request_id: "bot-after-restart-key".into(),
            thread_id: bot_tid.clone(),
            text: "replay delete after restart".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let bot_token_after = live_token(&env2.host, &env2.fake, &bot_tid).await;

    // 4. Cross-restart replay with identical clientRequestId + payload MUST return the exact
    //    completed OK response without re-prompting or failing `project_not_found`!
    let replayed_after_restart = goat_call(
        &env2.mcp_url,
        &bot_token_after,
        "project.delete",
        restart_del_args,
    )
    .await;
    assert_eq!(
        replayed_after_restart, deleted_before_restart,
        "cross-restart replay must match original delete outcome"
    );

    // Mismatched payload with the same clientRequestId after restart MUST fail with Conflict!
    let mismatch_after_restart = goat_call(
        &env2.mcp_url,
        &bot_token_after,
        "project.delete",
        json!({
            "projectId": proj_restart,
            "confirm": true,
            "force": false,
            "clientRequestId": "del-restart-key"
        }),
    )
    .await;
    assert_eq!(
        mismatch_after_restart["status"], "error",
        "{mismatch_after_restart}"
    );
    assert_eq!(mismatch_after_restart["error"]["code"], "conflict");
    assert_eq!(
        mismatch_after_restart["error"]["reason"],
        "idempotency_mismatch"
    );

    env2.shutdown().await;
}

#[tokio::test]
async fn queue_promote_to_steer_gates_approval_required_and_preserves_key_and_allows_auto() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;

    // 1. Thread in `RuntimeMode::ApprovalRequired` MUST be gated (cannot silently steer!).
    let approval_tid = start_thread(
        &env.host,
        "steer-approval-required",
        &repo,
        RuntimeMode::ApprovalRequired,
        None,
    )
    .await;
    let approval_token = live_token(&env.host, &env.fake, &approval_tid).await;

    let queued_reply = env
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "q-approval-1".into(),
            client_request_id: "queue-approval-followup-1".into(),
            thread_id: approval_tid.clone(),
            text: "Must not steer silently under ApprovalRequired".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let queued_id: InputId = queued_reply.input_id.expect("queued inputId");

    let denied = goat_call(
        &env.mcp_url,
        &approval_token,
        "queue.promote_to_steer",
        json!({
            "queuedRunId": queued_id,
            "clientRequestId": "promote-gated-key"
        }),
    )
    .await;
    assert_eq!(denied["status"], "error", "{denied}");
    assert_eq!(denied["error"]["code"], "permission_denied");
    assert_eq!(denied["error"]["reason"], "not_allowed");

    // Retrying with the same key and different args still returns `not_allowed` (key not burned).
    let denied_again = goat_call(
        &env.mcp_url,
        &approval_token,
        "queue.promote_to_steer",
        json!({
            "queuedRunId": "inp_other",
            "clientRequestId": "promote-gated-key"
        }),
    )
    .await;
    assert_eq!(denied_again["status"], "error", "{denied_again}");
    assert_eq!(denied_again["error"]["reason"], "not_allowed");

    // Verify no Steer was sent and the queued input is still pending.
    assert!(
        !env.fake.calls().into_iter().any(|c| matches!(
            c,
            FakeCall::Steer { thread_id, .. } if thread_id == approval_tid
        )),
        "ApprovalRequired thread must never silently execute Steer"
    );
    let listed = goat_call(&env.mcp_url, &approval_token, "queue.list", json!({})).await;
    assert!(
        listed["value"]["queuedRuns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["inputId"] == queued_id.as_str()),
        "queued input must stay pending after refused promote_to_steer: {listed}"
    );

    // 2. Thread in `RuntimeMode::Auto` is permitted to promote its pending queued input.
    let auto_tid = start_thread(&env.host, "steer-auto", &repo, RuntimeMode::Auto, None).await;
    let auto_token = live_token(&env.host, &env.fake, &auto_tid).await;

    let auto_queued = env
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "q-auto-1".into(),
            client_request_id: "queue-auto-followup-1".into(),
            thread_id: auto_tid.clone(),
            text: "Steer in Auto mode".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let auto_queued_id: InputId = auto_queued.input_id.expect("auto queued inputId");

    let promoted = goat_call(
        &env.mcp_url,
        &auto_token,
        "queue.promote_to_steer",
        json!({
            "queuedRunId": auto_queued_id,
            "clientRequestId": "promote-auto-ok"
        }),
    )
    .await;
    assert_eq!(promoted["status"], "ok", "{promoted}");
    assert_eq!(promoted["value"]["promoted"], true);
    assert_eq!(promoted["value"]["mode"], "steer");

    env.shutdown().await;
}

// P5-07: worktree.restore brings back a child thread's worktree that a forced removal snapshotted,
// through goat_call, with the same authorization and key replay as worktree.handoff.
#[tokio::test]
async fn worktree_restore_brings_back_a_snapshotted_child_worktree_and_replays() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;
    let parent = start_thread(&env.host, "rs-parent", &repo, RuntimeMode::FullAccess, None).await;
    let token = live_token(&env.host, &env.fake, &parent).await;
    let started = goat_call(
        &env.mcp_url,
        &token,
        "thread.start",
        json!({ "task": "child work", "clientRequestId": "rs-child" }),
    )
    .await;
    assert_eq!(started["status"], "ok", "{started}");
    let child = ThreadId::new(
        started["value"]["started"]["childThreadId"]
            .as_str()
            .unwrap_or_else(|| panic!("child threadId: {started}")),
    );
    let restricted = start_thread(
        &env.host,
        "rs-restricted",
        &repo,
        RuntimeMode::ApprovalRequired,
        None,
    )
    .await;
    let restricted_token = live_token(&env.host, &env.fake, &restricted).await;

    // The child gets a managed worktree, finishes its turn and leaves unsaved work in it.
    let handed = goat_call(
        &env.mcp_url,
        &token,
        "worktree.handoff",
        json!({ "threadId": child, "branch": "feat/restore-me", "startFromOrigin": false, "clientRequestId": "rs-handoff" }),
    )
    .await;
    assert_eq!(handed["status"], "ok", "{handed}");
    let wt = std::path::PathBuf::from(handed["value"]["worktreePath"].as_str().unwrap());
    let _ = env.fake.finish_turn(&child, "done");
    wait_until_idle(&env.host, &child).await;
    std::fs::write(wt.join("wip.txt"), "unsaved work\n").unwrap();

    let removed = goat_call(
        &env.mcp_url,
        &token,
        "worktree.remove",
        json!({ "threadId": child, "force": true, "clientRequestId": "rs-remove" }),
    )
    .await;
    assert_eq!(removed["status"], "ok", "{removed}");
    assert!(!wt.exists(), "the forced removal moved the worktree away");

    // Approval-required callers and threads the caller does not own are refused before any key.
    let denied = goat_call(
        &env.mcp_url,
        &restricted_token,
        "worktree.restore",
        json!({ "threadId": restricted, "clientRequestId": "rs-denied" }),
    )
    .await;
    assert_eq!(denied["error"]["reason"], "not_allowed", "{denied}");
    let foreign = goat_call(
        &env.mcp_url,
        &token,
        "worktree.restore",
        json!({ "threadId": restricted, "clientRequestId": "rs-foreign" }),
    )
    .await;
    assert_eq!(foreign["error"]["reason"], "not_your_child", "{foreign}");

    let args = json!({ "threadId": child, "clientRequestId": "rs-restore-1" });
    let restored = goat_call(&env.mcp_url, &token, "worktree.restore", args.clone()).await;
    assert_eq!(restored["status"], "ok", "{restored}");
    assert_eq!(restored["value"]["threadId"], child.as_str());
    assert_eq!(restored["value"]["restoredFrom"], "snapshot", "{restored}");
    assert_eq!(restored["value"]["branch"], "feat/restore-me");
    assert_eq!(
        std::fs::read_to_string(wt.join("wip.txt")).unwrap(),
        "unsaved work\n"
    );

    // The same key and arguments replay the first answer; other arguments under it conflict.
    let replay = goat_call(&env.mcp_url, &token, "worktree.restore", args).await;
    assert_eq!(replay, restored);
    let mismatch = goat_call(
        &env.mcp_url,
        &token,
        "worktree.restore",
        json!({ "threadId": child, "mode": "fresh", "clientRequestId": "rs-restore-1" }),
    )
    .await;
    assert_eq!(
        mismatch["error"]["reason"], "idempotency_mismatch",
        "{mismatch}"
    );

    // A worktree already in place answers present and changes nothing.
    let again = goat_call(
        &env.mcp_url,
        &token,
        "worktree.restore",
        json!({ "threadId": child, "clientRequestId": "rs-restore-2" }),
    )
    .await;
    assert_eq!(again["value"]["restoredFrom"], "present", "{again}");

    env.shutdown().await;
}

#[tokio::test]
async fn thread_delete_requires_single_call_human_confirmation_refuses_unscoped_targets_and_replays_across_restart()
 {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let data = base.join("data");
    let repo = base.join("repo");
    init_repo(&repo);

    let env = TestEnv::start(&data, false).await;
    let bot = start_thread_with_kind(
        &env.host,
        "tdel-bot",
        &repo,
        ThreadKind::Bot,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let token = live_token(&env.host, &env.fake, &bot).await;
    let delete = |args: Value| goat_call(&env.mcp_url, &token, "thread.delete", args);
    let delete_args = |thread: &ThreadId, key: &str| json!({"threadId": thread.as_str(), "confirm": true, "clientRequestId": key});

    async fn idle_worker(env: &TestEnv, repo: &Path, bot: &ThreadId, req: &str) -> ThreadId {
        let id = start_thread_with_kind(
            &env.host,
            req,
            repo,
            ThreadKind::Worker,
            RuntimeMode::FullAccess,
            None,
            Some(bot.clone()),
        )
        .await;
        let _ = live_token(&env.host, &env.fake, &id).await;
        assert!(env.fake.finish_turn(&id, "worker idle"));
        wait_until_idle(&env.host, &id).await;
        id
    }

    let project = goat_call(&env.mcp_url, &token, "project.create", json!({
        "title": "Delete launch fixture", "workspaceRoot": repo.display().to_string(), "clientRequestId": "tdel-project"
    })).await;
    assert_eq!(project["status"], "ok", "{project}");
    let launch = goat_call(&env.mcp_url, &token, "thread.launch", json!({
        "title": "Owned launch", "projectId": project["value"]["id"], "clientRequestId": "tdel-launch"
    })).await;
    assert_eq!(launch["status"], "ok", "{launch}");
    let launched = launch["value"]["threadId"].as_str().unwrap();
    let launch_args =
        json!({"threadId": launched, "confirm": true, "clientRequestId": "tdel-launch-delete"});
    let launch_pending = delete(launch_args.clone()).await;
    assert_eq!(launch_pending["status"], "needs_human", "{launch_pending}");
    resolve_approval_request(
        &env.host,
        &bot,
        launch_pending["handoff"]["handoffId"].as_str().unwrap(),
        RequestOutcome::Accept,
    )
    .await;
    let launch_deleted = delete(launch_args).await;
    assert_eq!(launch_deleted["status"], "ok", "{launch_deleted}");

    let worker = idle_worker(&env, &repo, &bot, "tdel-worker").await;
    let decline_args = delete_args(&worker, "tdel-decline");

    let pending = delete(decline_args.clone()).await;
    assert_eq!(pending["status"], "needs_human", "{pending}");
    assert!(
        env.host.store().card(&worker).is_some(),
        "pending approval must not delete the worker"
    );
    let pending_again = delete(decline_args.clone()).await;
    assert_eq!(
        pending_again["status"], "needs_human",
        "pending handoff must not burn clientRequestId: {pending_again}"
    );
    assert_eq!(
        pending_again["handoff"]["handoffId"],
        pending["handoff"]["handoffId"]
    );

    resolve_approval_request(
        &env.host,
        &bot,
        pending["handoff"]["handoffId"].as_str().unwrap(),
        RequestOutcome::Decline,
    )
    .await;
    let declined = delete(decline_args).await;
    assert_eq!(declined["status"], "error", "{declined}");
    assert_eq!(declined["error"]["code"], "permission_denied");
    assert_eq!(declined["error"]["reason"], "capability_denied");
    assert!(
        env.host.store().card(&worker).is_some(),
        "decline must keep the thread"
    );

    let session_worker = idle_worker(&env, &repo, &bot, "tdel-session").await;
    let session_args = delete_args(&session_worker, "tdel-session");
    let session_pending = delete(session_args.clone()).await;
    assert_eq!(
        session_pending["status"], "needs_human",
        "{session_pending}"
    );
    // The card offers one approval of this call or Decline: a session grant is refused and deletes nothing.
    let session_handoff = session_pending["handoff"]["handoffId"].as_str().unwrap();
    let session_grant = try_resolve_approval_request(
        &env.host,
        &bot,
        session_handoff,
        RequestOutcome::AcceptForSession,
    )
    .await
    .expect_err("a decision the card did not offer");
    assert_eq!(session_grant.reason, "invalid_request");
    let still_pending = delete(session_args.clone()).await;
    assert_eq!(still_pending["status"], "needs_human", "{still_pending}");
    assert_eq!(still_pending["handoff"]["handoffId"], session_handoff);
    assert!(
        env.host.store().card(&session_worker).is_some(),
        "a session grant must not delete"
    );
    resolve_approval_request(&env.host, &bot, session_handoff, RequestOutcome::Decline).await;
    let session_refused = delete(session_args).await;
    assert_eq!(session_refused["status"], "error", "{session_refused}");
    assert_eq!(session_refused["error"]["reason"], "capability_denied");
    assert!(
        env.host.store().card(&session_worker).is_some(),
        "a session grant must not delete"
    );

    let self_delete = delete(delete_args(&bot, "tdel-self")).await;
    assert_eq!(self_delete["status"], "error", "{self_delete}");
    assert_eq!(self_delete["error"]["code"], "permission_denied");
    assert!(env.host.store().card(&bot).is_some());

    let user = start_thread(&env.host, "tdel-user", &repo, RuntimeMode::FullAccess, None).await;
    let user_token = live_token(&env.host, &env.fake, &user).await;
    let outside = goat_call(
        &env.mcp_url,
        &user_token,
        "thread.delete",
        delete_args(&worker, "tdel-user"),
    )
    .await;
    assert_eq!(outside["status"], "error", "{outside}");
    assert_eq!(outside["error"]["code"], "permission_denied");
    assert!(env.host.store().card(&worker).is_some());
    assert!(env.fake.finish_turn(&user, "user idle"));
    wait_until_idle(&env.host, &user).await;

    let other_bot = start_thread_with_kind(
        &env.host,
        "tdel-other-bot",
        &repo,
        ThreadKind::Bot,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let _ = live_token(&env.host, &env.fake, &other_bot).await;
    let foreign = start_thread_with_kind(
        &env.host,
        "tdel-foreign",
        &repo,
        ThreadKind::Worker,
        RuntimeMode::FullAccess,
        None,
        Some(other_bot.clone()),
    )
    .await;
    let _ = live_token(&env.host, &env.fake, &foreign).await;
    assert!(env.fake.finish_turn(&foreign, "foreign idle"));
    wait_until_idle(&env.host, &foreign).await;
    let other = delete(delete_args(&foreign, "tdel-foreign")).await;
    assert_eq!(other["status"], "error", "{other}");
    assert_eq!(other["error"]["code"], "permission_denied");
    assert!(env.host.store().card(&foreign).is_some());

    let unowned = delete(delete_args(&user, "tdel-unowned")).await;
    assert_eq!(unowned["status"], "error", "{unowned}");
    assert_eq!(unowned["error"]["code"], "permission_denied");
    assert!(env.host.store().card(&user).is_some());

    let bot_target = delete(delete_args(&other_bot, "tdel-bot-target")).await;
    assert_eq!(bot_target["status"], "error", "{bot_target}");
    assert_eq!(bot_target["error"]["code"], "permission_denied");
    assert!(env.host.store().card(&other_bot).is_some());

    let remote = delete(json!({
        "threadId": worker.as_str(),
        "host": "other-machine",
        "confirm": true,
        "clientRequestId": "tdel-remote"
    }))
    .await;
    assert_eq!(remote["status"], "error", "{remote}");
    assert_eq!(remote["error"]["reason"], "invalid_params");

    let blank = delete(delete_args(&worker, "  ")).await;
    assert_eq!(blank["error"]["reason"], "invalid_params", "{blank}");

    let unconfirmed = delete(json!({
        "threadId": worker.as_str(),
        "confirm": false,
        "clientRequestId": "tdel-noconfirm"
    }))
    .await;
    assert_eq!(
        unconfirmed["error"]["reason"], "invalid_params",
        "{unconfirmed}"
    );
    let reused_after_invalid = delete(delete_args(&worker, "tdel-noconfirm")).await;
    assert_eq!(
        reused_after_invalid["status"], "needs_human",
        "invalid confirm must not burn the key: {reused_after_invalid}"
    );

    let target = idle_worker(&env, &repo, &bot, "tdel-ok").await;
    let ok_args = delete_args(&target, "tdel-ok");
    let awaiting = delete(ok_args.clone()).await;
    assert_eq!(awaiting["status"], "needs_human", "{awaiting}");
    resolve_approval_request(
        &env.host,
        &bot,
        awaiting["handoff"]["handoffId"].as_str().unwrap(),
        RequestOutcome::Accept,
    )
    .await;
    let deleted = delete(ok_args.clone()).await;
    assert_eq!(deleted["status"], "ok", "{deleted}");
    assert_eq!(
        deleted["value"],
        json!({"deleted": true, "threadId": target.as_str()})
    );
    assert!(
        env.host.store().card(&target).is_none(),
        "accepted delete removes the thread"
    );
    let replayed = delete(ok_args.clone()).await;
    assert_eq!(replayed, deleted, "same key replays the completed delete");

    let mismatch = delete(delete_args(&worker, "tdel-ok")).await;
    assert_eq!(
        mismatch["error"]["reason"], "idempotency_mismatch",
        "{mismatch}"
    );

    let second = idle_worker(&env, &repo, &bot, "tdel-second").await;
    let second_pending = delete(delete_args(&second, "tdel-second")).await;
    assert_eq!(second_pending["status"], "needs_human", "{second_pending}");
    assert_ne!(
        second_pending["handoff"]["handoffId"],
        awaiting["handoff"]["handoffId"]
    );
    assert!(env.host.store().card(&second).is_some());

    let running = start_thread_with_kind(
        &env.host,
        "tdel-running",
        &repo,
        ThreadKind::Worker,
        RuntimeMode::FullAccess,
        None,
        Some(bot.clone()),
    )
    .await;
    let _ = live_token(&env.host, &env.fake, &running).await;
    let running_args = delete_args(&running, "tdel-running");
    let running_pending = delete(running_args.clone()).await;
    assert_eq!(
        running_pending["status"], "needs_human",
        "{running_pending}"
    );
    resolve_approval_request(
        &env.host,
        &bot,
        running_pending["handoff"]["handoffId"].as_str().unwrap(),
        RequestOutcome::Accept,
    )
    .await;
    let running_refused = delete(running_args).await;
    assert_eq!(running_refused["status"], "error", "{running_refused}");
    assert!(
        env.host.store().card(&running).is_some(),
        "a live run is not deleted"
    );

    for pending in [&reused_after_invalid, &second_pending] {
        resolve_approval_request(
            &env.host,
            &bot,
            pending["handoff"]["handoffId"].as_str().unwrap(),
            RequestOutcome::Decline,
        )
        .await;
    }
    assert!(env.fake.finish_turn(&running, "worker finished"));
    wait_until_idle(&env.host, &running).await;

    assert!(env.fake.finish_turn(&bot, "before restart"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while env.host.store().card(&bot).unwrap().active_run_id.is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bot run did not finish");
    let fold = env.host.store().fold(&bot).unwrap();
    assert!(
        fold.open_requests
            .iter()
            .all(|request| request.kind == goat2_contracts::RequestKind::Resend)
    );
    for request in &fold.open_requests {
        resolve_approval_request(
            &env.host,
            &bot,
            request.request_id.as_str(),
            RequestOutcome::Dropped,
        )
        .await;
    }
    wait_until_idle(&env.host, &bot).await;
    env.shutdown().await;

    let env2 = TestEnv::start(&data, false).await;
    env2.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "tdel-after-restart".into(),
            client_request_id: "tdel-after-restart".into(),
            thread_id: bot.clone(),
            text: "replay thread delete".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let token_after = live_token(&env2.host, &env2.fake, &bot).await;
    let replayed_after = goat_call(&env2.mcp_url, &token_after, "thread.delete", ok_args).await;
    assert_eq!(
        replayed_after, deleted,
        "restart replay must match the completed delete"
    );
    assert!(env2.host.store().card(&target).is_none());
    let mismatch_after = goat_call(
        &env2.mcp_url,
        &token_after,
        "thread.delete",
        delete_args(&worker, "tdel-ok"),
    )
    .await;
    assert_eq!(
        mismatch_after["error"]["reason"], "idempotency_mismatch",
        "{mismatch_after}"
    );
    env2.shutdown().await;
}
