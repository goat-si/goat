//! Integration tests for remaining P5-P project lifecycle items:
//! - title-only project creation (v1 ManagedProjectFolders)
//! - force-deleting a project that has threads (v1 ProjectService.delete cascade)
//! - graceful handling when projects.json cannot be opened
//! - runOnSettle project scripts on manual and automatic thread settlement
//! - runAsCheck project scripts on run completion (v1 ObservedCheckService)

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    FollowUpMode, ProjectId, ProjectListInput, ProjectReadInput, RunId, ThreadCreated, ThreadId,
    ThreadKind,
};
#[cfg(unix)]
use goat2_contracts::{
    LogEvent, ParentRef, ProjectScript, ProjectScriptIcon, ProjectScriptIconKnown, ProjectText,
    SettledOverride, ThreadChanged, ThreadEnvMode, ThreadWorkspace,
};
use goat2_host::api::{Caller, McpHost, ProjectCreateArgs, SurfaceResult};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
#[cfg(unix)]
use goat2_host::projects::{
    ObservedCheckSkipReason, ObservedCheckState, ObservedCheckStatus, ProjectCreate, Projects,
    ProjectsOptions,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
#[cfg(unix)]
use goat2_host::store::ThreadStore;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    pred: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if pred(&frame) {
                return frame;
            }
        }
    }
}

async fn ws_cmd(
    ws: &mut (
             impl SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error>
             + StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
             + Unpin
         ),
    req_id: &str,
    mut frame: Value,
) -> Value {
    frame["reqId"] = json!(req_id);
    ws.send(Message::text(frame.to_string())).await.unwrap();
    let reply = until(ws, |f| {
        (f["type"] == "command_result" && f["reqId"] == req_id) || f["type"] == "error"
    })
    .await;
    assert_eq!(reply["type"], "command_result", "unexpected error: {reply}");
    reply
}

fn host_config(data_dir: &Path) -> HostConfig {
    HostConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    }
}

fn example_engine(cwd: &Path) -> goat2_contracts::EngineConfig {
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = cwd.display().to_string();
    card.engine
}

#[cfg(unix)]
fn mk_script(
    id: &str,
    command: &str,
    run_on_settle: Option<bool>,
    run_as_check: Option<bool>,
    check_in_shared_checkout: Option<bool>,
) -> ProjectScript {
    ProjectScript {
        id: ProjectText::parse(id).unwrap(),
        name: ProjectText::parse(id).unwrap(),
        command: ProjectText::parse(command).unwrap(),
        icon: ProjectScriptIcon::from(ProjectScriptIconKnown::Play),
        run_on_worktree_create: false,
        run_on_settle,
        stop_on_settle: None,
        run_as_check,
        check_in_shared_checkout,
        run_async: None,
        preview_url: None,
        auto_open_preview: None,
    }
}

#[cfg(unix)]
fn wt_workspace(repo: &Path, wt: Option<&Path>) -> ThreadWorkspace {
    let real_repo = std::fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let worktree_path = wt.map(|p| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .display()
            .to_string()
    });
    ThreadWorkspace {
        mode: if worktree_path.is_some() {
            ThreadEnvMode::Worktree
        } else {
            ThreadEnvMode::Local
        },
        root: real_repo.display().to_string(),
        worktree_path,
        branch: wt.map(|_| "feat/test".to_owned()),
        base_ref: wt.map(|_| "main".to_owned()),
        managed: wt.is_some(),
        preparation: wt.map(|_| goat2_contracts::WorktreePreparation::Ready),
        note: None,
        repository: None,
        same_repository: None,
    }
}

#[cfg(unix)]
async fn poll_file(path: &Path, timeout: Duration) -> Option<String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && !text.is_empty()
        {
            return Some(text);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
async fn poll_observed_check(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
    timeout: Duration,
) -> ObservedCheckState {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let state = host.observed_check(thread_id, run_id);
        if !state.pending {
            return state;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for observed check on {thread_id}/{run_id}: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
async fn wait_for_run_finished(host: &Host, thread_id: &ThreadId, timeout: Duration) -> RunId {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(card) = host.store().card(thread_id)
            && card.latest_run_completed_at.is_some()
            && card.status == goat2_contracts::ThreadStatus::Idle
            && let Ok(Some(run_id)) = host.store().latest_run_started(thread_id)
        {
            return run_id;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for run to finish on {thread_id}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Polls `ready` until it holds, failing the test with `what` once `timeout` passed.
#[cfg(unix)]
async fn wait_until(timeout: Duration, what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    while !ready() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait; the deadline fails the test
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn concurrent_create_projects_survive_host_restart() {
    let dir = tempfile::tempdir().unwrap();
    let roots = [dir.path().join("alpha"), dir.path().join("beta")];
    for root in &roots {
        std::fs::create_dir(root).unwrap();
    }
    let running = goat2_host::server::start_with_engine(
        host_config(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let url = format!("{}?token=ui-secret", running.ready.ws_url);
    let (mut first_ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let (mut second_ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

    let (first, second) = tokio::join!(
        ws_cmd(
            &mut first_ws,
            "one",
            json!({"type":"create_project", "clientRequestId":"one", "title":"Alpha", "workspaceRoot":roots[0]})
        ),
        ws_cmd(
            &mut second_ws,
            "two",
            json!({"type":"create_project", "clientRequestId":"two", "title":"Beta", "workspaceRoot":roots[1]})
        ),
    );
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(second["ok"], true, "{second}");
    let first_project = first["value"]["projectCreated"].clone();
    let second_project = second["value"]["projectCreated"].clone();
    assert_ne!(first_project["id"], second_project["id"]);

    drop(first_ws);
    drop(second_ws);
    running.shutdown().await;
    let restarted = goat2_host::server::start_with_engine(
        host_config(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", restarted.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_projects", "subId":"after-restart"}).to_string(),
    ))
    .await
    .unwrap();
    let frame = until(&mut ws, |f| f["subId"] == "after-restart").await;
    assert_eq!(frame["type"], "projects", "{frame}");
    let projects = frame["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 2, "{frame}");
    assert!(projects.contains(&first_project), "{frame}");
    assert!(projects.contains(&second_project), "{frame}");
    drop(ws);
    restarted.shutdown().await;
}

#[tokio::test]
async fn title_only_create_scaffolds_git_repo_and_replays_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start_with_engine(
        host_config(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();

    let first = ws_cmd(
        &mut ws,
        "r1",
        json!({"type":"create_project","clientRequestId":"k-title-1","title":"My Demo App"}),
    )
    .await;
    assert_eq!(first["ok"], true, "{first}");
    let created = &first["value"]["projectCreated"];
    assert_eq!(created["title"], "My Demo App");
    let root = Path::new(created["workspaceRoot"].as_str().unwrap());
    assert!(root.is_dir(), "workspace root created on disk: {root:?}");
    assert!(root.join(".git").exists(), "git repo initialized");
    assert!(root.join("README.md").is_file(), "README.md written");
    assert!(
        root.join("assets/icon.svg").is_file(),
        "assets/icon.svg written"
    );

    // Keyed retry replays the exact same project without creating a second folder.
    let retry = ws_cmd(
        &mut ws,
        "r2",
        json!({"type":"create_project","clientRequestId":"k-title-1","title":"My Demo App"}),
    )
    .await;
    assert_eq!(retry["ok"], true, "{retry}");
    assert_eq!(retry["value"]["projectCreated"], *created);

    // Second title-only project with same title claims `-2`.
    let second = ws_cmd(
        &mut ws,
        "r3",
        json!({"type":"create_project","clientRequestId":"k-title-2","title":"My Demo App"}),
    )
    .await;
    assert_eq!(second["ok"], true, "{second}");
    let second_root = second["value"]["projectCreated"]["workspaceRoot"]
        .as_str()
        .unwrap();
    assert!(
        second_root.ends_with("/my-demo-app-2"),
        "collision gets -2 suffix: {second_root}"
    );

    // Extra options on title-only creation are refused with project_invalid (v1 handlers.ts:161-170).
    let with_flag = ws_cmd(
        &mut ws,
        "r4",
        json!({"type":"create_project","clientRequestId":"k-title-bad","title":"Bad","createWorkspaceRootIfMissing":true}),
    )
    .await;
    assert_eq!(
        with_flag["error"]["reason"], "project_invalid",
        "{with_flag}"
    );
}

#[tokio::test]
async fn force_delete_project_deletes_idle_archived_and_running_threads() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let running = goat2_host::server::start_with_engine(
        host_config(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..Default::default()
        }))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();

    let created = ws_cmd(
        &mut ws,
        "r1",
        json!({"type":"create_project","clientRequestId":"k-create","title":"Demo","workspaceRoot":repo}),
    )
    .await;
    assert_eq!(created["ok"], true, "{created}");
    let project_id = created["value"]["projectCreated"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Thread 1: idle
    let t1 = ws_cmd(
        &mut ws,
        "t1",
        json!({
            "type": "start_thread",
            "clientRequestId": "k-thread-1",
            "kind": "user",
            "projectId": project_id,
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"}
        }),
    )
    .await;
    assert_eq!(t1["ok"], true, "{t1}");
    let t1_id = t1["value"]["threadId"].as_str().unwrap().to_owned();

    // Thread 2: actively running (auto_finish: false)
    let t2 = ws_cmd(
        &mut ws,
        "t2",
        json!({
            "type": "start_thread",
            "clientRequestId": "k-thread-2",
            "kind": "user",
            "projectId": project_id,
            "text": "keep running",
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"}
        }),
    )
    .await;
    assert_eq!(t2["ok"], true, "{t2}");
    let t2_id = t2["value"]["threadId"].as_str().unwrap().to_owned();

    // Thread 3: archived
    let t3 = ws_cmd(
        &mut ws,
        "t3",
        json!({
            "type": "start_thread",
            "clientRequestId": "k-thread-3",
            "kind": "user",
            "projectId": project_id,
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"}
        }),
    )
    .await;
    assert_eq!(t3["ok"], true, "{t3}");
    let t3_id = t3["value"]["threadId"].as_str().unwrap().to_owned();
    let arch = ws_cmd(
        &mut ws,
        "a3",
        json!({"type":"archive_thread","clientRequestId":"k-arch-3","threadId":t3_id,"archived":true}),
    )
    .await;
    assert_eq!(arch["ok"], true, "{arch}");

    // Without force -> project_not_empty.
    let unforced = ws_cmd(
        &mut ws,
        "d1",
        json!({"type":"delete_project","clientRequestId":"k-del-no","projectId":project_id,"force":false}),
    )
    .await;
    assert_eq!(
        unforced["error"]["reason"], "project_not_empty",
        "{unforced}"
    );

    // With force -> stops running thread, deletes all threads, soft-deletes project, leaves folder on disk.
    let forced = ws_cmd(
        &mut ws,
        "d2",
        json!({"type":"delete_project","clientRequestId":"k-del-yes","projectId":project_id,"force":true}),
    )
    .await;
    assert_eq!(forced["ok"], true, "{forced}");
    assert!(forced["value"]["project"]["deletedAt"].is_string());
    assert!(repo.is_dir(), "workspace folder stays on disk");

    // Keyed retry replays the deleted project.
    let retry = ws_cmd(
        &mut ws,
        "d3",
        json!({"type":"delete_project","clientRequestId":"k-del-yes","projectId":project_id,"force":true}),
    )
    .await;
    assert_eq!(retry["ok"], true, "{retry}");
    assert_eq!(retry["value"]["project"], forced["value"]["project"]);

    // All three threads (idle, running, archived) are gone.
    for (idx, tid) in [t1_id, t2_id, t3_id].iter().enumerate() {
        let check = ws_cmd(
            &mut ws,
            &format!("chk{idx}"),
            json!({"type":"settle_thread","clientRequestId":format!("k-chk-{idx}"),"threadId":tid}),
        )
        .await;
        assert_eq!(check["error"]["reason"], "thread_not_found", "{check}");
    }
}

#[tokio::test]
async fn corrupt_projects_json_is_handled_gracefully_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let corrupt_path = dir.path().join("projects.json");
    let corrupt_bytes = b"{not valid json!!!";
    std::fs::write(&corrupt_path, corrupt_bytes).unwrap();

    let running = goat2_host::server::start_with_engine(
        host_config(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();

    // subscribe_projects returns not_available error without closing WS.
    ws.send(Message::text(
        json!({"type":"subscribe_projects","subId":"p1"}).to_string(),
    ))
    .await
    .unwrap();
    let err_frame = until(&mut ws, |f| f["type"] == "error" && f["subId"] == "p1").await;
    assert_eq!(err_frame["code"], "not_available", "{err_frame}");

    // Project frames return not_available.
    let create = ws_cmd(
        &mut ws,
        "c1",
        json!({"type":"create_project","clientRequestId":"k1","title":"X"}),
    )
    .await;
    assert_eq!(create["error"]["reason"], "not_available", "{create}");

    // start_thread with projectId returns not_available.
    let with_project = ws_cmd(
        &mut ws,
        "s0",
        json!({
            "type": "start_thread",
            "clientRequestId": "k-thread-proj",
            "kind": "user",
            "projectId": "p1",
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"}
        }),
    )
    .await;
    assert_eq!(
        with_project["error"]["reason"], "not_available",
        "{with_project}"
    );

    // Non-project threads still work!
    let thread = ws_cmd(
        &mut ws,
        "s1",
        json!({
            "type": "start_thread",
            "clientRequestId": "k-thread",
            "kind": "user",
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"}
        }),
    )
    .await;
    assert_eq!(thread["ok"], true, "{thread}");

    // Corrupt file on disk was never modified or deleted.
    assert_eq!(std::fs::read(&corrupt_path).unwrap(), corrupt_bytes);

    // MCP project calls on a host with corrupt projects.json return projects_unavailable cleanly.
    let mcp_dir = tempfile::tempdir().unwrap();
    let mcp_corrupt = mcp_dir.path().join("projects.json");
    std::fs::write(&mcp_corrupt, corrupt_bytes).unwrap();
    let (store, _) = LaneAStore::open(mcp_dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            mcp_dir.path().to_path_buf(),
            1,
            "token".into(),
            mcp_dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(mcp_dir.path()).unwrap(),
    )
    .unwrap();
    let bot = Caller {
        process_generation: 1,
        thread_id: ThreadId::new("bot"),
        run_id: RunId::new("run"),
        kind: ThreadKind::Bot,
    };
    let val = |r: SurfaceResult| serde_json::to_value(r).unwrap();
    assert_eq!(
        val(host
            .mcp()
            .project_list(
                &bot,
                ProjectListInput {
                    host: None,
                    cursor: None,
                    limit: None
                }
                .into()
            )
            .await)["error"]["reason"],
        "projects_unavailable"
    );
    assert_eq!(
        val(host
            .mcp()
            .project_read(
                &bot,
                ProjectReadInput {
                    project_id: ProjectId::new("p1"),
                    host: None
                }
            )
            .await)["error"]["reason"],
        "projects_unavailable"
    );
    let create_args: ProjectCreateArgs =
        serde_json::from_value(json!({"title":"x","clientRequestId":"k"})).unwrap();
    assert_eq!(
        val(host.mcp().project_create(&bot, create_args).await)["error"]["reason"],
        "projects_unavailable"
    );
}

#[cfg(unix)]
fn setup_script_host_with_engine(
    root: &Path,
    repo: &Path,
    scripts: Vec<ProjectScript>,
    threads: Vec<(ThreadId, Option<PathBuf>, Option<ParentRef>, ThreadKind)>,
    timeout: Option<Duration>,
    fake_script: FakeScript,
) -> (Host, Arc<FakeEngine>) {
    std::fs::create_dir_all(repo).unwrap();
    let projects = Projects::open(ProjectsOptions::for_data_dir(root)).unwrap();
    projects
        .create(ProjectCreate {
            project_id: ProjectId::new("p1"),
            title: ProjectText::parse("Demo").unwrap(),
            workspace_root: repo.display().to_string(),
            create_workspace_root_if_missing: false,
            scripts: Some(scripts),
            key: None,
        })
        .unwrap();
    drop(projects);

    let (store, _) = LaneAStore::open(root).unwrap();
    for (thread_id, wt, parent, kind) in threads {
        let cwd = wt.as_deref().unwrap_or(repo);
        store
            .create(
                &thread_id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind,
                    title: thread_id.as_str().to_owned(),
                    project_id: Some(ProjectId::new("p1")),
                    bot_id: None,
                    parent,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: Some(wt_workspace(repo, wt.as_deref())),
                    client_request_id: None,
                    request_hash: None,
                    engine: example_engine(cwd),
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }

    let mut opts = HostOptions::new(
        root.to_path_buf(),
        1,
        "token".into(),
        root.display().to_string(),
    );
    opts.project_script_shell = Some(PathBuf::from("/bin/sh"));
    if let Some(t) = timeout {
        opts.observed_check_timeout = t;
        opts.observed_check_timeout_after_output = true;
    }
    let engine = Arc::new(FakeEngine::new(fake_script));
    let host = Host::open(
        opts,
        Arc::new(store),
        engine.clone(),
        StallRecorder::open(root).unwrap(),
    )
    .unwrap();
    (host, engine)
}

#[cfg(unix)]
fn setup_script_host(
    root: &Path,
    repo: &Path,
    scripts: Vec<ProjectScript>,
    threads: Vec<(ThreadId, Option<PathBuf>, Option<ParentRef>, ThreadKind)>,
    timeout: Option<Duration>,
    fake_script: FakeScript,
) -> Host {
    setup_script_host_with_engine(root, repo, scripts, threads, timeout, fake_script).0
}

#[cfg(unix)]
#[tokio::test]
async fn run_on_settle_executes_in_worktree_with_v1_env_and_dedupes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = root.join("repo");
    let wt = root.join("wt-1");
    std::fs::create_dir_all(&wt).unwrap();
    let marker = root.join("settle-marker.txt");
    let count_file = root.join("settle-count.txt");
    // Write count_file BEFORE marker so polling marker guarantees count_file already exists (AGENTS.md).
    let cmd = format!(
        "echo x >> '{}' && printf '%s|%s|%s|%s|%s' \"$PWD\" \"$GOAT_PROJECT_ROOT\" \"$GOAT_WORKTREE_PATH\" \"${{T3CODE_WORKTREE_PATH-unset}}\" \"$NO_COLOR\" > '{}'",
        count_file.display(),
        marker.display()
    );
    let tid = ThreadId::new("t-wt");
    let host = setup_script_host(
        root,
        &repo,
        vec![mk_script("clean", &cmd, Some(true), None, None)],
        vec![(tid.clone(), Some(wt.clone()), None, ThreadKind::User)],
        None,
        FakeScript::default(),
    );
    host.start(&[]).await.unwrap();

    host.organize(
        &tid,
        goat2_host::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();

    let written = poll_file(&marker, Duration::from_secs(10))
        .await
        .expect("runOnSettle script should have written marker file");
    let real_repo = std::fs::canonicalize(&repo).unwrap().display().to_string();
    let real_wt = std::fs::canonicalize(&wt).unwrap().display().to_string();
    assert_eq!(written, format!("{real_wt}|{real_repo}|{real_wt}|unset|1"));

    // Repeating settle with unchanged settledAt is a no-op and must NOT run the script a second time.
    host.organize(
        &tid,
        goat2_host::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();
    // Unsettle and re-settle with a *new* settledAt: proves runOnSettle runs again for a new settlement.
    host.organize(&tid, goat2_host::thread_actions::OrganizeOp::Unsettle)
        .await
        .unwrap();
    host.organize(
        &tid,
        goat2_host::thread_actions::OrganizeOp::Settle {
            settled_at: Some("2026-12-01T12:00:00.000Z".into()),
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();
    // Poll until count_file has 2 lines (first settle + re-settle, proving the duplicate settle ran 0 times).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let lines = std::fs::read_to_string(&count_file).unwrap_or_default();
        if lines.lines().count() >= 2 {
            assert_eq!(
                lines.lines().count(),
                2,
                "duplicate settle must be deduped: {lines:?}"
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for re-settle run"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn run_on_settle_fires_on_auto_settle_and_respects_v1_guards() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = root.join("repo");
    let wt_auto = root.join("wt-auto");
    let wt_shared = root.join("wt-shared");
    let wt_sub = root.join("wt-sub");
    let wt_missing = root.join("wt-missing");
    std::fs::create_dir_all(&wt_auto).unwrap();
    std::fs::create_dir_all(&wt_shared).unwrap();
    std::fs::create_dir_all(&wt_sub).unwrap();

    let log_file = root.join("settle-log.txt");
    // Script appends its PWD and exits non-zero (7) to also verify failures never roll back settle!
    let cmd = format!("echo \"$PWD\" >> '{}' && exit 7", log_file.display());

    let t_auto = ThreadId::new("t-auto");
    let t_local = ThreadId::new("t-local");
    let t_shared_1 = ThreadId::new("t-shared-1");
    let t_shared_2 = ThreadId::new("t-shared-2");
    let t_sub_parent = ThreadId::new("t-sub-parent");
    let t_sub_child = ThreadId::new("t-sub-child");
    let t_missing = ThreadId::new("t-missing");

    let host = setup_script_host(
        root,
        &repo,
        vec![mk_script("clean", &cmd, Some(true), None, None)],
        vec![
            (
                t_auto.clone(),
                Some(wt_auto.clone()),
                None,
                ThreadKind::User,
            ),
            (t_local.clone(), None, None, ThreadKind::User),
            (
                t_shared_1.clone(),
                Some(wt_shared.clone()),
                None,
                ThreadKind::User,
            ),
            (
                t_shared_2.clone(),
                Some(wt_shared.clone()),
                None,
                ThreadKind::User,
            ),
            (
                t_sub_parent.clone(),
                Some(wt_sub.clone()),
                None,
                ThreadKind::User,
            ),
            (
                t_sub_child.clone(),
                Some(wt_sub.clone()),
                Some(ParentRef {
                    thread_id: t_sub_parent.clone(),
                    by_item_id: goat2_contracts::ItemId::new("item-1"),
                    wake_policy: Default::default(),
                }),
                ThreadKind::Worker,
            ),
            (
                t_missing.clone(),
                Some(wt_missing.clone()),
                None,
                ThreadKind::User,
            ),
        ],
        None,
        FakeScript::default(),
    );
    host.start(&[]).await.unwrap();

    // 1. Shared checkout (no worktreePath) skips runOnSettle.
    let c_local = host
        .organize(
            &t_local,
            goat2_host::thread_actions::OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(c_local.settled_override, Some(SettledOverride::Settled));

    // 2. Missing worktree skips runOnSettle gracefully without failing settle.
    let c_missing = host
        .organize(
            &t_missing,
            goat2_host::thread_actions::OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(c_missing.settled_override, Some(SettledOverride::Settled));

    // 3. Shared worktree with another unsettled thread (t_shared_2 kept unsettled via auto-settle off) skips runOnSettle.
    host.organize(
        &t_shared_2,
        goat2_host::thread_actions::OrganizeOp::SetAutoSettle { enabled: false },
    )
    .await
    .unwrap();
    host.organize(
        &t_shared_1,
        goat2_host::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();

    // 4. Subagent sharing a worktree with another thread (even archived/settled) skips runOnSettle.
    let _ = host.store().append(
        &t_sub_parent,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(Some("2026-11-01T00:00:00.000Z".into())),
            ..Default::default()
        }))],
    );
    host.organize(
        &t_sub_child,
        goat2_host::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();

    // 5. Auto-settle triggers runOnSettle on t_auto (and non-zero exit 7 does NOT roll back settle).
    let settled_count = host.sweep_auto_settle_after(Duration::ZERO).await;
    assert!(settled_count >= 1);
    let logged = poll_file(&log_file, Duration::from_secs(10))
        .await
        .expect("auto-settle should trigger runOnSettle");
    let real_wt_auto = std::fs::canonicalize(&wt_auto)
        .unwrap()
        .display()
        .to_string();
    let real_wt_shared = std::fs::canonicalize(&wt_shared)
        .unwrap()
        .display()
        .to_string();
    let real_wt_sub = std::fs::canonicalize(&wt_sub)
        .unwrap()
        .display()
        .to_string();
    let logged_lines: Vec<&str> = logged.lines().collect();
    assert_eq!(
        logged_lines,
        vec![real_wt_auto.as_str()],
        "only wt_auto may run (must exclude wt_shared={real_wt_shared} and wt_sub={real_wt_sub}): {logged_lines:?}"
    );
    // Verify t_auto remained settled despite exit code 7.
    let card_auto = host.store().card(&t_auto).unwrap();
    assert_eq!(card_auto.settled_override, Some(SettledOverride::Settled));
}

#[cfg(unix)]
#[tokio::test]
async fn run_as_check_records_exit_code_redacted_output_and_handles_shared_missing_and_timeout() {
    use goat2_host::api::WsHost;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = root.join("repo");
    let wt_ok = root.join("wt-ok");
    let wt_fail = root.join("wt-fail");
    let wt_missing = root.join("wt-missing");
    std::fs::create_dir_all(&wt_ok).unwrap();
    std::fs::create_dir_all(&wt_fail).unwrap();

    // Script outputs env & a synthetic secret, and exits 7 when in wt-fail.
    let cmd = "echo \"cwd=$PWD wt=${GOAT_WORKTREE_PATH:-NONE}\"; echo \"Authorization: Bearer ghp_1234567890abcdefghijklmnopqrstuvwx\"; case \"$PWD\" in *wt-fail) exit 7 ;; *) exit 0 ;; esac";

    let t_ok = ThreadId::new("t-ok");
    let t_fail = ThreadId::new("t-fail");
    let t_shared = ThreadId::new("t-shared");
    let t_missing = ThreadId::new("t-missing");

    let host = setup_script_host(
        root,
        &repo,
        vec![mk_script("check", cmd, None, Some(true), None)],
        vec![
            (t_ok.clone(), Some(wt_ok.clone()), None, ThreadKind::User),
            (
                t_fail.clone(),
                Some(wt_fail.clone()),
                None,
                ThreadKind::User,
            ),
            (t_shared.clone(), None, None, ThreadKind::User),
            (
                t_missing.clone(),
                Some(wt_missing.clone()),
                None,
                ThreadKind::User,
            ),
        ],
        None,
        FakeScript::default(),
    );
    host.start(&[]).await.unwrap();

    // Trigger a completed run on each runnable thread.
    for (idx, tid) in [&t_ok, &t_fail, &t_shared].iter().enumerate() {
        host.command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": format!("r{idx}"),
                "clientRequestId": format!("k-send-{idx}"),
                "threadId": tid,
                "text": "hello",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    }

    // Sending to a prepared (Ready) worktree thread whose folder is already missing fails closed
    // with a typed refusal naming the recovery path instead of starting a turn against a missing cwd.
    let missing_err = host
        .command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": "r-missing",
                "clientRequestId": "k-send-missing",
                "threadId": t_missing,
                "text": "hello",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .expect_err("send_input must refuse when the thread's worktree is missing");
    assert_eq!(
        missing_err.code,
        goat2_contracts::AgentSurfaceErrorCode::Unavailable,
        "{missing_err:?}"
    );
    assert_eq!(missing_err.reason, "worktree_missing", "{missing_err:?}");
    assert!(!missing_err.retryable, "{missing_err:?}");
    assert!(
        missing_err.message.contains("no longer exists")
            && missing_err.message.contains("recreate or restore"),
        "expected refusal to name recovery path, got: {}",
        missing_err.message
    );

    let r_ok = wait_for_run_finished(&host, &t_ok, Duration::from_secs(10)).await;
    let s_ok = poll_observed_check(&host, &t_ok, &r_ok, Duration::from_secs(10)).await;
    let c_ok = s_ok.check.expect("check recorded");
    assert_eq!(c_ok.status, ObservedCheckStatus::Completed);
    assert_eq!(c_ok.exit_code, Some(0));
    assert!(c_ok.duration_ms.is_some());
    let tail = c_ok.output_tail.as_deref().unwrap_or("");
    let real_wt_ok = std::fs::canonicalize(&wt_ok).unwrap().display().to_string();
    assert!(tail.contains(&format!("wt={real_wt_ok}")), "{tail}");
    assert!(
        !tail.contains("ghp_1234567890abcdefghijklmnopqrstuvwx"),
        "secret must be redacted from check output tail: {tail}"
    );

    let r_fail = wait_for_run_finished(&host, &t_fail, Duration::from_secs(10)).await;
    let s_fail = poll_observed_check(&host, &t_fail, &r_fail, Duration::from_secs(10)).await;
    let c_fail = s_fail.check.expect("failing check recorded");
    assert_eq!(c_fail.status, ObservedCheckStatus::Completed);
    assert_eq!(c_fail.exit_code, Some(7));

    let r_shared = wait_for_run_finished(&host, &t_shared, Duration::from_secs(10)).await;
    let s_shared = poll_observed_check(&host, &t_shared, &r_shared, Duration::from_secs(10)).await;
    let c_shared = s_shared.check.expect("skipped check recorded");
    assert_eq!(c_shared.status, ObservedCheckStatus::Skipped);
    assert_eq!(
        c_shared.skip_reason,
        Some(ObservedCheckSkipReason::SharedCheckout)
    );

    // If a worktree disappears while a run is already in flight, the post-turn check records
    // ObservedCheckSkipReason::WorktreeMissing rather than falling back to the project root.
    let dir_vanish = tempfile::tempdir().unwrap();
    let root_vanish = dir_vanish.path();
    let repo_vanish = root_vanish.join("repo");
    let wt_vanish = root_vanish.join("wt-vanish");
    std::fs::create_dir_all(&wt_vanish).unwrap();
    let t_vanish = ThreadId::new("t-vanish");
    let (host_vanish, engine_vanish) = setup_script_host_with_engine(
        root_vanish,
        &repo_vanish,
        vec![mk_script("check", cmd, None, Some(true), None)],
        vec![(
            t_vanish.clone(),
            Some(wt_vanish.clone()),
            None,
            ThreadKind::User,
        )],
        None,
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    );
    host_vanish.start(&[]).await.unwrap();
    host_vanish
        .command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": "r-vanish",
                "clientRequestId": "k-send-vanish",
                "threadId": t_vanish,
                "text": "hello",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while engine_vanish.active_turn(&t_vanish).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for t_vanish turn to start"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::remove_dir_all(&wt_vanish).unwrap();
    assert!(
        engine_vanish.finish_turn(&t_vanish, "done"),
        "expected active turn on t_vanish"
    );
    let r_vanish = wait_for_run_finished(&host_vanish, &t_vanish, Duration::from_secs(10)).await;
    let s_vanish =
        poll_observed_check(&host_vanish, &t_vanish, &r_vanish, Duration::from_secs(10)).await;
    let c_vanish = s_vanish.check.expect("missing worktree skip recorded");
    assert_eq!(c_vanish.status, ObservedCheckStatus::Skipped);
    assert_eq!(
        c_vanish.skip_reason,
        Some(ObservedCheckSkipReason::WorktreeMissing)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_as_check_in_shared_checkout_runs_without_worktree_env_and_timeout_kills_child() {
    use goat2_host::api::WsHost;
    // 1. checkInSharedCheckout = true runs in project root WITHOUT GOAT_WORKTREE_PATH.
    let dir1 = tempfile::tempdir().unwrap();
    let repo1 = dir1.path().join("repo");
    let t_shared = ThreadId::new("t-shared-optin");
    let host1 = setup_script_host(
        dir1.path(),
        &repo1,
        vec![mk_script(
            "check",
            "printf '%s|%s|%s' \"$PWD\" \"$GOAT_PROJECT_ROOT\" \"${GOAT_WORKTREE_PATH:-UNSET}\"",
            None,
            Some(true),
            Some(true),
        )],
        vec![(t_shared.clone(), None, None, ThreadKind::User)],
        None,
        FakeScript::default(),
    );
    host1.start(&[]).await.unwrap();
    host1
        .command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": "r1",
                "clientRequestId": "k1",
                "threadId": t_shared,
                "text": "go",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let r1 = wait_for_run_finished(&host1, &t_shared, Duration::from_secs(10)).await;
    let s1 = poll_observed_check(&host1, &t_shared, &r1, Duration::from_secs(10)).await;
    let c1 = s1.check.expect("shared check ran");
    assert_eq!(c1.status, ObservedCheckStatus::Completed);
    assert_eq!(c1.exit_code, Some(0));
    let real_repo1 = std::fs::canonicalize(&repo1).unwrap().display().to_string();
    assert_eq!(
        c1.output_tail.as_deref(),
        Some(format!("{real_repo1}|{real_repo1}|UNSET").as_str())
    );

    // 2. Timeout kills process group and records TimedOut.
    // observed_check_timeout_after_output waits (up to 10s) for `echo started` before arming the
    // 300ms deadline, obeying AGENTS.md's fake-child deadline rule under arbitrary CPU load.
    let dir2 = tempfile::tempdir().unwrap();
    let repo2 = dir2.path().join("repo");
    let wt2 = dir2.path().join("wt-timeout");
    std::fs::create_dir_all(&wt2).unwrap();
    let cmd = "echo started && sleep 30";
    let t_to = ThreadId::new("t-timeout");
    let host2 = setup_script_host(
        dir2.path(),
        &repo2,
        vec![mk_script("check", cmd, None, Some(true), None)],
        vec![(t_to.clone(), Some(wt2.clone()), None, ThreadKind::User)],
        Some(Duration::from_millis(300)),
        FakeScript::default(),
    );
    host2.start(&[]).await.unwrap();
    host2
        .command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": "r2",
                "clientRequestId": "k2",
                "threadId": t_to,
                "text": "go",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let r2 = wait_for_run_finished(&host2, &t_to, Duration::from_secs(10)).await;
    let s2 = poll_observed_check(&host2, &t_to, &r2, Duration::from_secs(10)).await;
    let c2 = s2.check.expect("timed out check recorded");
    assert_eq!(c2.status, ObservedCheckStatus::TimedOut);
    assert_eq!(c2.exit_code, None);
    assert_eq!(c2.duration_ms, Some(300));
    assert_eq!(c2.output_tail.as_deref(), Some("started"));

    // 3. An interrupted run does NOT trigger runAsCheck AND immediately reports pending: false
    // (never stuck pending: true for non-completed or unknown/restarted runs).
    // Each stop is sent only once the engine reached a known point: a stop sent as soon as
    // run.started is on disk lands in the pre-run checkpoint (the host answers Stop there since
    // #4525) and ends the run before the engine sees it, so the input stays queued (case 3b).
    let dir3 = tempfile::tempdir().unwrap();
    let repo3 = dir3.path().join("repo");
    let wt3 = dir3.path().join("wt-interrupted-run");
    let wt3b = dir3.path().join("wt-stopped-before-start");
    std::fs::create_dir_all(&wt3).unwrap();
    std::fs::create_dir_all(&wt3b).unwrap();
    let should_not_exist = dir3.path().join("should-not-run.txt");
    let t_interrupted = ThreadId::new("t-interrupted-run");
    let t_unstarted = ThreadId::new("t-stopped-before-start");
    let (host3, fake3) = setup_script_host_with_engine(
        dir3.path(),
        &repo3,
        vec![mk_script(
            "check",
            &format!("echo ran > '{}'", should_not_exist.display()),
            None,
            Some(true),
            None,
        )],
        vec![
            (
                t_interrupted.clone(),
                Some(wt3.clone()),
                None,
                ThreadKind::User,
            ),
            (
                t_unstarted.clone(),
                Some(wt3b.clone()),
                None,
                ThreadKind::User,
            ),
        ],
        None,
        FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    );
    host3.start(&[]).await.unwrap();
    // 3a. Stopped after the engine took the turn: the run is interrupted, its input is delivered
    // and the thread is Idle again.
    host3
        .command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": "r3",
                "clientRequestId": "k3",
                "threadId": t_interrupted,
                "text": "go",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    wait_until(
        Duration::from_secs(10),
        "the engine to take the turn",
        || fake3.active_turn(&t_interrupted).is_some(),
    )
    .await;
    host3
        .command(
            serde_json::from_value(json!({
                "type": "stop_thread",
                "reqId": "r4",
                "clientRequestId": "k4",
                "threadId": t_interrupted
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let r3 = wait_for_run_finished(&host3, &t_interrupted, Duration::from_secs(10)).await;
    assert_eq!(
        host3
            .store()
            .card(&t_interrupted)
            .unwrap()
            .latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::StoppedByPerson)
    );
    let state3 = host3.observed_check(&t_interrupted, &r3);
    assert!(!state3.pending, "interrupted run must not report pending");
    assert!(state3.check.is_none());

    // 3b. Stopped while the turn start is still inside the engine: the empty interrupt cancels
    // the held start, the run ends as stopped before it started and its input stays queued under
    // the hold (the card reads Queued, never Idle).
    let start_hold = fake3.hold_all_turn_starts();
    fake3.empty_interrupts_cancel_held_starts(true);
    host3
        .command(
            serde_json::from_value(json!({
                "type": "send_input",
                "reqId": "r5",
                "clientRequestId": "k5",
                "threadId": t_unstarted,
                "text": "go",
                "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    wait_until(
        Duration::from_secs(10),
        "the turn start to wait in the engine",
        || fake3.turn_starts_held_by_all() > 0,
    )
    .await;
    host3
        .command(
            serde_json::from_value(json!({
                "type": "stop_thread",
                "reqId": "r6",
                "clientRequestId": "k6",
                "threadId": t_unstarted
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    wait_until(
        Duration::from_secs(10),
        "the stopped start to finish",
        || {
            host3
                .store()
                .card(&t_unstarted)
                .is_some_and(|card| card.latest_run_completed_at.is_some())
        },
    )
    .await;
    let card3b = host3.store().card(&t_unstarted).unwrap();
    drop(start_hold);
    assert_eq!(
        card3b.latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::StoppedByPerson)
    );
    assert_eq!(card3b.status, goat2_contracts::ThreadStatus::Queued);
    assert_eq!(fake3.starts_cancelled_by_empty_interrupts(), 1);
    let r3b = host3
        .store()
        .latest_run_started(&t_unstarted)
        .unwrap()
        .expect("stopped start wrote run.started");
    let state3b = host3.observed_check(&t_unstarted, &r3b);
    assert!(
        !state3b.pending,
        "a run stopped before it started must not report pending"
    );
    assert!(state3b.check.is_none());
    assert!(
        !should_not_exist.exists(),
        "interrupted run must not trigger runAsCheck"
    );
    // Any unknown/restarted unclaimed run also reports pending: false immediately.
    let unknown = host3.observed_check(&t_interrupted, &RunId::new("run-never-claimed"));
    assert!(!unknown.pending && unknown.check.is_none());
}

/// Regression test for P0 ABBA deadlock: a running bot thread inside project `P` calling MCP
/// `project.update` (holding `fence_lock(&T)` then acquiring `Projects.ops`) concurrently with
/// `delete_project(P, force: true)` (calling `HostThreads::delete_thread` -> `fence_lock(&T)`)
/// must complete cleanly with zero deadlock.
#[tokio::test]
async fn force_delete_does_not_deadlock_with_concurrent_project_update_on_running_thread() {
    use goat2_host::api::{ProjectUpdateArgs, WsHost};
    use goat2_host::engine::fake::FakeCall;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let (store, _) = LaneAStore::open(root).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let host = Host::open(
        HostOptions::new(
            root.to_path_buf(),
            1,
            "token".into(),
            root.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(root).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let created = host
        .command(
            serde_json::from_value(json!({
                "type": "create_project",
                "reqId": "c1",
                "clientRequestId": "k-c1",
                "title": "RaceProj",
                "workspaceRoot": repo
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let project_id = created.project_created.unwrap().project.id;

    let thread_id = ThreadId::new("bot-in-proj");
    host.store()
        .create(
            &thread_id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Bot,
                title: "bot".into(),
                project_id: Some(project_id.clone()),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: example_engine(&repo),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    host.command(
        serde_json::from_value(json!({
            "type": "send_input",
            "reqId": "s1",
            "clientRequestId": "k-s1",
            "threadId": thread_id,
            "text": "work",
            "mode": "followup"
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    // Wait for the bot run's MCP caller grant.
    let caller = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let token = fake.calls().into_iter().find_map(|call| match call {
                FakeCall::Start {
                    thread_id: id,
                    mcp_token,
                    ..
                } if id == thread_id => Some(mcp_token),
                _ => None,
            });
            if let Some(grant) = token.as_deref().and_then(|t| host.mcp().grant(t))
                && let Ok(caller) = host.mcp().caller(&grant).await
            {
                break caller;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let update_args: ProjectUpdateArgs = serde_json::from_value(json!({
        "projectId": project_id,
        "title": "Renamed",
        "clientRequestId": "k-upd"
    }))
    .unwrap();
    let delete_cmd: goat2_contracts::ClientFrame = serde_json::from_value(json!({
        "type": "delete_project",
        "reqId": "d1",
        "clientRequestId": "k-del",
        "projectId": project_id,
        "force": true
    }))
    .unwrap();

    // Run both concurrently under a tight timeout: neither may deadlock.
    let (upd_res, del_res) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            host.mcp().project_update(&caller, update_args),
            host.command(delete_cmd)
        )
    })
    .await
    .expect("concurrent project.update and force delete_project must not deadlock");
    let _ = upd_res;
    let deleted = del_res.expect("force delete_project must succeed");
    assert!(deleted.project.unwrap().deleted_at.is_some());
    assert!(host.store().card(&thread_id).is_none());
}
