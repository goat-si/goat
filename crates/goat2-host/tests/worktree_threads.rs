//! P5-W card wiring end to end on the fake engine, with real temporary git repositories:
//! a thread started in a new worktree (Part 5 criterion 2) and a preparation failure with Retry
//! (criterion 3).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, LogEvent, ModelSelection, PreparationFailureReason, ThreadId, ThreadKind,
    TurnItemBody, WorkspaceStrategy, WorktreePreparation,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

struct T {
    host: Host,
    fake: FakeEngine,
    data: PathBuf,
}

async fn open(data: &Path) -> T {
    open_with(data, FakeScript::default()).await
}

async fn open_with(data: &Path, script: FakeScript) -> T {
    let (store, report) = LaneAStore::open(data).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(script);
    let stall = StallRecorder::open(data).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(data.to_path_buf(), 1, "ui-token".into(), "/tmp".into())
    };
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T {
        host,
        fake,
        data: data.to_path_buf(),
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A project with a blocking goat.json setup script that leaves a marker in the worktree.
fn project(dir: &Path) -> PathBuf {
    let root = dir.join("project");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "hello\n").unwrap();
    std::fs::write(
        root.join("goat.json"),
        r#"{"scripts":[{"name":"Setup","command":"echo prepared > .setup-done","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), ".setup-done\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    root
}

fn strategy(json: serde_json::Value) -> WorkspaceStrategy {
    serde_json::from_value(json).unwrap()
}

async fn start(t: &T, key: &str, cwd: &Path, ws: WorkspaceStrategy) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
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
            text: Some(format!("work for {key}")),
            mode: None,
            workspace_strategy: Some(ws),
            machine: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

fn events(t: &T, id: &ThreadId) -> Vec<LogEvent> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .map(|l| l.event)
        .collect()
}

async fn eventually(what: &str, secs: u64, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn preparation(t: &T, id: &ThreadId) -> Option<WorktreePreparation> {
    t.host
        .store()
        .card(id)
        .and_then(|c| c.workspace)
        .and_then(|w| w.preparation)
}

fn turns(t: &T, id: &ThreadId) -> Vec<Vec<String>> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Turn {
                thread_id,
                input_ids,
                ..
            } if &thread_id == id => Some(input_ids),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn criterion_2_three_threads_get_their_own_prepared_worktree_before_the_agent_starts() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let ws = || {
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        )
    };
    let ids = [
        start(&t, "a", &root, ws()).await,
        start(&t, "b", &root, ws()).await,
        start(&t, "c", &root, ws()).await,
    ];
    for id in &ids {
        eventually("the run starts", 60, || !turns(&t, id).is_empty()).await;
        assert_eq!(preparation(&t, id), Some(WorktreePreparation::Ready));
        // the workspace was ready before the send boundary
        let evs = events(&t, id);
        let ready = evs.iter().position(|e| matches!(e, LogEvent::ThreadChanged(c)
            if c.workspace.as_ref().and_then(|w| w.as_ref()).and_then(|w| w.preparation.clone()) == Some(WorktreePreparation::Ready)));
        let started = evs
            .iter()
            .position(|e| matches!(e, LogEvent::RunStarted(_)));
        assert!(
            ready.unwrap() < started.unwrap(),
            "ready before run.started"
        );
    }
    let paths: Vec<PathBuf> = ids
        .iter()
        .map(|id| {
            PathBuf::from(
                t.host
                    .store()
                    .card(id)
                    .unwrap()
                    .workspace
                    .unwrap()
                    .worktree_path
                    .unwrap(),
            )
        })
        .collect();
    let mut distinct = paths.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), 3, "{paths:?}");
    for (i, p) in paths.iter().enumerate() {
        assert!(
            p.starts_with(t.data.join("worktrees").join("project")),
            "{}",
            p.display()
        );
        // the setup script ran in each worktree before the agent started
        assert_eq!(
            std::fs::read_to_string(p.join(".setup-done")).unwrap(),
            "prepared\n"
        );
        std::fs::write(p.join("README.md"), format!("thread {i}\n")).unwrap();
    }
    for (i, p) in paths.iter().enumerate() {
        assert_eq!(
            std::fs::read_to_string(p.join("README.md")).unwrap(),
            format!("thread {i}\n")
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.join("README.md")).unwrap(),
        "hello\n"
    );
    let card = t.host.store().card(&ids[0]).unwrap();
    let ws = card.workspace.unwrap();
    assert!(
        ws.branch.as_deref().unwrap().starts_with("goat/"),
        "{:?}",
        ws.branch
    );
    assert_eq!(ws.base_ref.as_deref(), Some("main"));
    assert!(ws.managed);
}

#[tokio::test]
async fn criterion_3_a_failed_preparation_waits_for_retry_and_runs_the_same_input() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let upstream = project(dir.path());
    let remote = dir.path().join("remote.git");
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            "--bare",
            upstream.to_str().unwrap(),
            remote.to_str().unwrap(),
        ],
    );
    let clone = dir.path().join("clone");
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    // "the network is down": the remote cannot be reached
    let away = dir.path().join("away.git");
    std::fs::rename(&remote, &away).unwrap();
    let t = open(&data).await;
    let id = start(
        &t,
        "net",
        &clone,
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true}),
        ),
    )
    .await;
    eventually("the preparation fails", 60, || {
        preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let evs = events(&t, &id);
    let item = evs
        .iter()
        .find_map(|e| match e {
            LogEvent::ItemCompleted(i) => match &i.item.body {
                TurnItemBody::WorkspacePreparation {
                    error,
                    can_retry,
                    log,
                    reason,
                } => Some((error.clone(), *can_retry, log.clone(), reason.clone())),
                _ => None,
            },
            _ => None,
        })
        .expect("a workspace_preparation item");
    assert!(item.1, "Retry is offered");
    assert_eq!(item.3, Some(PreparationFailureReason::Fetch));
    assert!(item.0.contains("Could not fetch main"), "{}", item.0);
    assert!(item.2.unwrap().contains("Fetching main from its remote."));
    assert!(
        !evs.iter().any(|e| matches!(e, LogEvent::RunStarted(_))),
        "nothing was sent"
    );
    // never resent by itself
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(turns(&t, &id).is_empty());
    let accepted = |t: &T| {
        events(t, &id)
            .iter()
            .filter(|e| e.type_tag() == "input.accepted")
            .count()
    };
    assert_eq!(accepted(&t), 1);

    // the network is back; Retry continues the same run without a new message
    std::fs::rename(&away, &remote).unwrap();
    t.host
        .command(ClientFrame::RetryThread {
            req_id: "r-retry".into(),
            client_request_id: "retry-1".into(),
            thread_id: id.clone(),
        })
        .await
        .unwrap();
    eventually("the run starts after Retry", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Ready));
    assert_eq!(accepted(&t), 1, "no new message");
    assert_eq!(turns(&t, &id).len(), 1);
    // Retry is refused when nothing failed
    let refused = t
        .host
        .command(ClientFrame::RetryThread {
            req_id: "r-retry2".into(),
            client_request_id: "retry-2".into(),
            thread_id: id.clone(),
        })
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("Only a failed workspace preparation can be retried"),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_host_stopped_while_preparing_shows_a_failed_preparation_with_retry() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    std::fs::write(
        root.join("goat.json"),
        r#"{"scripts":[{"name":"Slow","command":"sleep 20","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    git(&root, &["commit", "-q", "-am", "slow setup"]);
    let t = open(&data).await;
    let id = start(
        &t,
        "slow",
        &root,
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        ),
    )
    .await;
    eventually("the setup script runs", 30, || {
        events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::ThreadChanged(_)))
            && preparation(&t, &id) == Some(WorktreePreparation::Preparing)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    t.host.shutdown().await;
    drop(t);
    let t = open(&data).await;
    eventually("the interrupted preparation is settled", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let failed = events(&t, &id).iter().any(|e| {
        matches!(e, LogEvent::ItemCompleted(i)
        if matches!(&i.item.body, TurnItemBody::WorkspacePreparation { can_retry: true, error, .. }
            if error.contains("GOAT stopped while it was preparing")))
    });
    assert!(failed, "a failed preparation item with Retry");
    assert!(
        !events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunStarted(_)))
    );
}

#[test]
fn initial_workspaces_by_strategy() {
    let dir = tempfile::tempdir().unwrap();
    let ws = goat2_host::worktree::prepare::initial_workspace(
        dir.path(),
        &strategy(serde_json::json!({"type": "existing_worktree", "worktreePath": "/w/tree"})),
    );
    assert_eq!(ws.worktree_path.as_deref(), Some("/w/tree"));
    let root_ws = goat2_host::worktree::prepare::initial_workspace(
        dir.path(),
        &strategy(serde_json::json!({"type": "root"})),
    );
    assert_eq!(root_ws.preparation, None);
    assert_eq!(root_ws.root, dir.path().to_string_lossy());
}

// MCP thread.start (P5-W for P5-M): workspace, topLevel and the runtime mode ceiling.

/// A thread whose turn stays open, so it can call MCP; and its caller.
async fn mcp_parent(
    t: &T,
    root: &Path,
    mode: Option<goat2_contracts::RuntimeMode>,
) -> (ThreadId, goat2_host::api::Caller) {
    use goat2_host::api::McpHost;
    let id = t
        .host
        .command(ClientFrame::StartThread {
            req_id: "r-parent".into(),
            client_request_id: "parent".into(),
            kind: ThreadKind::User,
            title: Some("parent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: mode,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: Some("parent work".into()),
            mode: None,
            workspace_strategy: None,
            machine: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("the parent runs", 30, || !turns(t, &id).is_empty()).await;
    let token = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        })
        .unwrap();
    let grant = t.host.grant(&token).unwrap();
    let start = Instant::now();
    loop {
        match t.host.caller(&grant).await {
            Ok(caller) => return (id, caller),
            Err(e) => {
                assert!(start.elapsed() < Duration::from_secs(5), "{e:?}");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }
}

fn started_id(r: &goat2_host::api::SurfaceResult) -> ThreadId {
    let goat2_host::api::SurfaceResult::Ok { value } = r else {
        panic!("not ok: {r:?}")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

fn refused(r: &goat2_host::api::SurfaceResult) -> String {
    let goat2_host::api::SurfaceResult::Error { error } = r else {
        panic!("not refused: {r:?}")
    };
    error.reason.clone()
}

fn manual() -> FakeScript {
    FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }
}

#[tokio::test]
async fn mcp_thread_start_prepares_a_worktree_before_the_task_and_a_retry_reuses_it() {
    use goat2_host::api::{McpHost, ThreadStartArgs};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open_with(&data, manual()).await;
    let (parent, me) = mcp_parent(&t, &root, None).await;
    let args = || ThreadStartArgs {
        task: "child work".into(),
        client_request_id: Some("k1".into()),
        workspace: Some(strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        )),
        ..Default::default()
    };
    let child = started_id(&t.host.thread_start(&me, args()).await);
    eventually("the child runs", 60, || !turns(&t, &child).is_empty()).await;
    assert_eq!(preparation(&t, &child), Some(WorktreePreparation::Ready));
    let card = t.host.store().card(&child).unwrap();
    let worktree = PathBuf::from(card.workspace.unwrap().worktree_path.unwrap());
    assert!(
        worktree.starts_with(data.join("worktrees")),
        "{}",
        worktree.display()
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join(".setup-done")).unwrap(),
        "prepared\n"
    );
    // ready before the task was sent
    let evs = events(&t, &child);
    let ready = evs.iter().position(|e| matches!(e, LogEvent::ThreadChanged(c)
        if c.workspace.as_ref().and_then(|w| w.as_ref()).and_then(|w| w.preparation.clone()) == Some(WorktreePreparation::Ready)));
    let run = evs
        .iter()
        .position(|e| matches!(e, LogEvent::RunStarted(_)));
    assert!(ready.unwrap() < run.unwrap());
    assert_eq!(card.parent.unwrap().thread_id, parent);
    // the same key again: the same child, no second worktree
    let again = t.host.thread_start(&me, args()).await;
    assert_eq!(started_id(&again), child);
    let goat2_host::api::SurfaceResult::Ok { value } = &again else {
        unreachable!()
    };
    assert_eq!(value["deduplicated"], true);
    assert_eq!(value["started"]["workspace"]["preparation"], "ready");
    let worktrees = git(&root, &["worktree", "list", "--porcelain"]);
    assert_eq!(worktrees.matches("worktree ").count(), 2, "{worktrees}");
}

#[tokio::test]
async fn mcp_thread_start_top_level_and_the_runtime_mode_ceiling() {
    use goat2_contracts::RuntimeMode;
    use goat2_contracts::StartMode;
    use goat2_host::api::{McpHost, ThreadStartArgs};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open_with(&data, manual()).await;
    let (parent, me) = mcp_parent(&t, &root, Some(RuntimeMode::AutoAcceptEdits)).await;
    let start = |a: ThreadStartArgs| {
        let me = me.clone();
        let host = t.host.clone();
        async move { host.thread_start(&me, a).await }
    };
    // above the ceiling, or a mode this build does not know: refused before anything is written
    for mode in [
        RuntimeMode::FullAccess,
        RuntimeMode::Auto,
        RuntimeMode::Unknown("root".into()),
    ] {
        let r = start(ThreadStartArgs {
            task: "x".into(),
            top_level: Some(true),
            runtime_mode: Some(mode),
            ..Default::default()
        })
        .await;
        assert_eq!(refused(&r), "runtime_mode_ceiling");
    }
    // a top-level thread cannot be waited on
    let r = start(ThreadStartArgs {
        task: "x".into(),
        top_level: Some(true),
        mode: Some(StartMode::Wait),
        ..Default::default()
    })
    .await;
    assert_eq!(refused(&r), "invalid_params");
    // omitted: the caller's own mode; no parent edge
    let top = started_id(
        &start(ThreadStartArgs {
            task: "on its own".into(),
            top_level: Some(true),
            client_request_id: Some("top".into()),
            ..Default::default()
        })
        .await,
    );
    let card = t.host.store().card(&top).unwrap();
    assert!(card.parent.is_none());
    assert_eq!(card.kind, ThreadKind::User);
    assert_eq!(card.engine.runtime_mode, RuntimeMode::AutoAcceptEdits);
    assert!(
        !events(&t, &parent)
            .iter()
            .any(|e| matches!(e, LogEvent::ChildStarted(c) if c.child_thread_id == top))
    );
    eventually("the top-level thread runs", 30, || {
        !turns(&t, &top).is_empty()
    })
    .await;
    // a retry of the top-level start finds it and adds no parent edge
    let again = start(ThreadStartArgs {
        task: "on its own".into(),
        top_level: Some(true),
        client_request_id: Some("top".into()),
        ..Default::default()
    })
    .await;
    assert_eq!(started_id(&again), top);
    assert!(
        !events(&t, &parent)
            .iter()
            .any(|e| matches!(e, LogEvent::ChildStarted(c) if c.child_thread_id == top))
    );
    // a child at or below the ceiling
    let child = started_id(
        &start(ThreadStartArgs {
            task: "child".into(),
            runtime_mode: Some(RuntimeMode::ApprovalRequired),
            ..Default::default()
        })
        .await,
    );
    let card = t.host.store().card(&child).unwrap();
    assert_eq!(card.engine.runtime_mode, RuntimeMode::ApprovalRequired);
    assert_eq!(card.parent.unwrap().thread_id, parent);
}
