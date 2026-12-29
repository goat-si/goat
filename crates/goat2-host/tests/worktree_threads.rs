//! P5-W card wiring end to end on the fake engine, with real temporary git repositories:
//! a thread started in a new worktree (Part 5 criterion 2) and a preparation failure with Retry
//! (criterion 3).

use goat2_host_mcp_dispatch::HostMcp as _;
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
use goat2_host::store::{LaneAStore, StoreCardUpdate};

struct T {
    host: Host,
    fake: FakeEngine,
    data: PathBuf,
}

/// The open-file check answers "nothing open, complete" in these tests, so they never depend on
/// the machine's lsof (v1 OpenHandleRunnerRef; lidge's lsof warns about other users' mounts).
fn quiet_lsof() -> goat2_host::worktree::handles::OpenHandles {
    goat2_host::worktree::handles::OpenHandles {
        complete: true,
        holders: Vec::new(),
    }
}

async fn open(data: &Path) -> T {
    let _ = goat2_host::worktree::handles::TEST_RUNNER.set(quiet_lsof);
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
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            ))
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
    let out = goat2_host_testkit::git()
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

/// Approves the `goat.json` setup script (if any) in `root` for `data` so fail-closed SHA-256
/// verification accepts the test fixture's script.
fn approve_goat_json_setup(data: &Path, root: &Path) {
    let Ok(text) = std::fs::read_to_string(root.join("goat.json")) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(scripts) = json.get("scripts").and_then(|v| v.as_array()) else {
        return;
    };
    for script in scripts {
        if script.get("runOnWorktreeCreate").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let Some(name) = script.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(command) = script.get("command").and_then(|v| v.as_str()) else {
            continue;
        };
        let spec = goat2_host::worktree::setup_script::ProjectScriptSpec {
            id: name.to_owned(),
            name: name.to_owned(),
            command: command.to_owned(),
            run_on_worktree_create: true,
            run_async: script.get("async").and_then(|v| v.as_bool()),
        };
        goat2_host::worktree::setup_script::approve_project_setup_script(data, root, root, &spec)
            .unwrap();
        break;
    }
}

async fn start(t: &T, key: &str, cwd: &Path, ws: WorkspaceStrategy) -> ThreadId {
    approve_goat_json_setup(&t.data, cwd);
    t.host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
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
            project_id: None,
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

fn indexed_active_run(data: &Path, id: &ThreadId) -> i64 {
    rusqlite::Connection::open(data.join("cards.sqlite"))
        .unwrap()
        .query_row(
            "SELECT active_run FROM cards WHERE id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .unwrap()
}

/// A failed preparation holds its input for Retry: nothing starts, nothing reads as starting,
/// and the thread does not count as busy.
fn failed_and_idle(t: &T, id: &ThreadId) -> bool {
    preparation(t, id) == Some(WorktreePreparation::Failed)
        && t.host
            .store()
            .fold(id)
            .is_some_and(|f| f.starting_input_ids.is_empty())
        && t.host.busy_threads() == 0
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
async fn skip_setup_requires_the_latest_refusal_run() {
    // The setup-script digest gate is opt-in (owner ruling); this B1 card flow runs in strict
    // mode in a child process so the env var never leaks into other tests in this binary.
    if std::env::var_os("GOAT2_TEST_SETUP_STRICT_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["skip_setup_requires_the_latest_refusal_run", "--exact"])
            .env("GOAT2_TEST_SETUP_STRICT_CHILD", "1")
            .env("GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let start: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": "start", "clientRequestId": "skip-start",
        "kind": "user", "cwd": root, "text": "work",
        "modelSelection": {"instanceId": "codex", "model": "test-model"},
        "workspaceStrategy": {"type": "worktree", "baseRef": "main", "startFromOrigin": false}
    }))
    .unwrap();
    let id = t.host.command(start).await.unwrap().thread_id.unwrap();
    let refusals = || {
        events(&t, &id)
            .into_iter()
            .filter_map(|e| match e {
                LogEvent::ItemCompleted(i)
                    if matches!(
                        &i.item.body,
                        TurnItemBody::WorkspacePreparation {
                            setup_script_approval: Some(_),
                            ..
                        }
                    ) =>
                {
                    Some(i.run_id.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    eventually("first setup refusal", 60, || {
        refusals().len() == 1 && preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let a = refusals()[0].clone();
    let retry = |key: &str, skip, run| ClientFrame::RetryThread {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        skip_setup: skip,
        expected_run_id: run,
    };
    t.host
        .command(retry("normal-retry", None, None))
        .await
        .unwrap();
    eventually("second setup refusal", 60, || {
        refusals().len() == 2 && preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let b = refusals()[1].clone();
    assert_ne!(a, b);
    let path = PathBuf::from(workspace(&t, &id).worktree_path.unwrap());
    assert!(
        t.host
            .command(retry("missing", Some(true), None))
            .await
            .is_err()
    );
    assert!(
        t.host
            .command(retry("stale", Some(true), Some(a)))
            .await
            .is_err()
    );
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Failed));
    assert!(!path.join(".setup-done").exists());
    t.host
        .command(retry("current", Some(true), Some(b)))
        .await
        .unwrap();
    eventually("skip starts the queued run", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Ready));
    assert!(!path.join(".setup-done").exists());
    t.host.shutdown().await;
}

#[tokio::test]
async fn concurrent_duplicate_starts_prepare_one_real_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "hello\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    let t = open(&data).await;
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": "first", "clientRequestId": "worktree-concurrent",
        "kind": "user", "title": "worktree concurrent", "cwd": root,
        "modelSelection": {"instanceId": "codex", "model": "test-model"},
        "text": "do work",
        "workspaceStrategy": {"type": "worktree", "baseRef": "main", "startFromOrigin": false}
    }))
    .unwrap();
    let (first, second) = tokio::join!(t.host.command(frame.clone()), t.host.command(frame));
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first.thread_id, second.thread_id);
    assert!(first.deduped == Some(true) || second.deduped == Some(true));
    let id = first.thread_id.unwrap();
    eventually("real worktree prepared", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Ready)
    })
    .await;
    assert_eq!(
        t.host
            .store()
            .cards()
            .iter()
            .filter(|card| card.title == "worktree concurrent")
            .count(),
        1
    );
    let card = t.host.store().card(&id).unwrap();
    let path = PathBuf::from(card.workspace.unwrap().worktree_path.unwrap());
    assert!(path.join(".git").is_file());
    let worktrees = git(&root, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        worktrees
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        2
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn delayed_duplicate_start_replays_one_thread_and_real_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let existing_ids: std::collections::HashSet<_> = t
        .host
        .store()
        .cards()
        .into_iter()
        .map(|card| card.id)
        .collect();
    approve_goat_json_setup(&data, &root);
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": "first", "clientRequestId": "worktree-replay",
        "kind": "user", "title": "worktree replay", "cwd": root,
        "modelSelection": {"instanceId": "codex", "model": "test-model"},
        "text": "do work",
        "workspaceStrategy": {"type": "worktree", "baseRef": "main", "startFromOrigin": false}
    }))
    .unwrap();
    let first = t.host.command(frame.clone()).await.unwrap();
    let id = first.thread_id.clone().unwrap();
    eventually("real worktree prepared", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Ready)
    })
    .await;
    let card = t.host.store().card(&id).unwrap();
    let path = PathBuf::from(card.workspace.unwrap().worktree_path.unwrap());
    assert!(path.join(".git").is_file());
    assert_eq!(
        std::fs::canonicalize(git(&path, &["rev-parse", "--show-toplevel"])).unwrap(),
        std::fs::canonicalize(&path).unwrap()
    );

    let replay = t.host.command(frame).await.unwrap();
    assert_eq!(replay.thread_id, Some(id.clone()));
    assert_eq!(replay.deduped, Some(true));
    let added: Vec<_> = t
        .host
        .store()
        .cards()
        .into_iter()
        .filter(|card| !existing_ids.contains(&card.id))
        .map(|card| card.id)
        .collect();
    assert_eq!(added, vec![id]);
    let worktrees = git(&root, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        worktrees
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        2,
        "{worktrees}"
    );
    t.host.shutdown().await;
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
        let start_wait = Instant::now();
        while turns(&t, id).is_empty() {
            assert!(
                start_wait.elapsed() < Duration::from_secs(60),
                "the run did not start: {:?} {:?}",
                t.host.store().card(id).and_then(|c| c.workspace),
                events(&t, id)
                    .iter()
                    .filter_map(|e| match e {
                        LogEvent::ItemCompleted(i) => Some(format!("{:?}", i.item.body)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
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
async fn failed_missing_base_allows_cancelling_the_unsent_input() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let id = start(
        &t,
        "missing-base",
        &root,
        strategy(serde_json::json!({
            "type": "worktree", "baseRef": "no-such-base", "startFromOrigin": false
        })),
    )
    .await;
    eventually("missing base fails and withdraws admission", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Failed)
            && t.host
                .store()
                .fold(&id)
                .is_some_and(|f| f.starting_input_ids.is_empty())
            && t.host.busy_threads() == 0
    })
    .await;
    let fold = t.host.store().fold(&id).unwrap();
    assert!(fold.active_run_id.is_none());
    assert_eq!(indexed_active_run(&data, &id), 0);
    let input_id = fold.queued_inputs[0].input_id.clone();
    t.host
        .command(ClientFrame::CancelQueued {
            req_id: "cancel".into(),
            client_request_id: "cancel-missing".into(),
            thread_id: id.clone(),
            input_id,
            machine: None,
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    assert!(t.host.store().fold(&id).unwrap().queued_inputs.is_empty());
    assert!(turns(&t, &id).is_empty());
    assert!(!root.join(".setup-done").exists());
    assert!(
        !events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunStarted(_) | LogEvent::RunFinished(_)))
    );
    t.host.shutdown().await;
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
    eventually(
        "failed preparation withdraws its start and is idle",
        30,
        || {
            t.host
                .store()
                .fold(&id)
                .is_some_and(|f| f.starting_input_ids.is_empty())
                && t.host.busy_threads() == 0
        },
    )
    .await;
    let fold = t.host.store().fold(&id).unwrap();
    assert_eq!(fold.queued_inputs.len(), 1);
    let original_input = fold.queued_inputs[0].input_id.to_string();
    assert!(fold.active_run_id.is_none());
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
                    ..
                } => Some((error.clone(), *can_retry, log.clone(), reason.clone())),
                _ => None,
            },
            _ => None,
        })
        .expect("a workspace_preparation item");
    assert!(item.1, "Retry is offered");
    // The thread reads failed while it waits for Retry (its input is queued, nothing runs);
    // queued would show it as working (lane G's Dev S7 check).
    assert_eq!(
        t.host.store().card(&id).unwrap().status,
        goat2_contracts::ThreadStatus::Failed
    );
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

    t.host.shutdown().await;
    drop(t);
    let t = open(&data).await;
    eventually("failed queue remains idle after restart", 30, || {
        t.host.busy_threads() == 0
    })
    .await;
    let fold = t.host.store().fold(&id).unwrap();
    assert!(fold.starting_input_ids.is_empty());
    assert!(fold.active_run_id.is_none());
    assert_eq!(fold.queued_inputs.len(), 1);
    assert!(
        !events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunFinished(_)))
    );

    // the network is back; Retry continues the same run without a new message
    std::fs::rename(&away, &remote).unwrap();
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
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
    assert_ne!(
        t.host.store().card(&id).unwrap().status,
        goat2_contracts::ThreadStatus::Failed,
        "Retry leaves the failed state"
    );
    assert_eq!(turns(&t, &id).len(), 1);
    assert_eq!(turns(&t, &id)[0], vec![original_input]);
    // Retry is refused when nothing failed
    let refused = t
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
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
    let ready = dir.path().join("ready");
    let gate = dir.path().join("never");
    gated_setup(
        &root,
        &gate,
        &format!("touch '{}'; ", ready.display()),
        "true",
    );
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
    // the setup child itself says it runs
    eventually("the setup script runs", 30, || ready.exists()).await;
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Preparing));
    let made = workspace(&t, &id).worktree_path;
    assert!(made.is_some());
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
    // the worktree the interrupted attempt made stays on the card, so Retry continues in it
    assert_eq!(workspace(&t, &id).worktree_path, made);
    assert!(
        !events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunStarted(_)))
    );
}

/// A goat.json setup script that waits (bounded) for `gate` to exist, then runs `then`.
fn gated_setup(root: &Path, gate: &Path, before: &str, then: &str) {
    let script = format!(
        "{before}i=0; while [ ! -f '{}' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; {then}",
        gate.display()
    );
    let json = serde_json::json!({"scripts": [{"name": "Setup", "command": script,
        "runOnWorktreeCreate": true, "async": false}]});
    std::fs::write(root.join("goat.json"), json.to_string()).unwrap();
    git(root, &["commit", "-q", "-am", "gated setup"]);
}

fn workspace(t: &T, id: &ThreadId) -> goat2_contracts::ThreadWorkspace {
    t.host.store().card(id).unwrap().workspace.unwrap()
}

/// `git worktree list --porcelain` blocks: (path, locked).
fn worktrees(root: &Path) -> Vec<(String, bool)> {
    git(root, &["worktree", "list", "--porcelain"])
        .split("\n\n")
        .map(|b| {
            let path = b
                .lines()
                .find_map(|l| l.strip_prefix("worktree "))
                .unwrap_or_default()
                .to_string();
            (path, b.lines().any(|l| l.starts_with("locked")))
        })
        .collect()
}

#[tokio::test]
async fn a_parent_stopping_a_child_while_its_worktree_is_prepared_keeps_the_child_from_starting() {
    use goat2_host::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let gate = dir.path().join("go");
    gated_setup(&root, &gate, "", "echo prepared > .setup-done");
    approve_goat_json_setup(&data, &root);
    // turns stay open: the parent's run is live when it stops its child
    let t = open_with(
        &data,
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await;
    let parent = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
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
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: Some("lead".into()),
            mode: None,
            workspace_strategy: None,
            machine: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("the parent runs", 30, || !turns(&t, &parent).is_empty()).await;
    let child = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            interaction_mode: None,
            context_records: None,
            attachments: None,
            req_id: "r-child".into(),
            client_request_id: "child".into(),
            kind: ThreadKind::Worker,
            title: Some("child".into()),
            bot_id: None,
            parent: Some(parent.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: Some("work".into()),
            mode: None,
            workspace_strategy: Some(strategy(
                serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
            )),
            machine: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    // The worktree is on the card while its setup still waits, and git's creation lock is gone,
    // so cancelling the setup cannot leave a lock behind.
    eventually("the new worktree is recorded", 30, || {
        workspace(&t, &child).worktree_path.is_some()
    })
    .await;
    assert_eq!(
        preparation(&t, &child),
        Some(WorktreePreparation::Preparing)
    );
    let path = workspace(&t, &child).worktree_path.unwrap();
    eventually("the creation lock is released before setup", 30, || {
        worktrees(&root).iter().any(|(p, locked)| {
            !locked && Path::new(p).ends_with(Path::new(&path).file_name().unwrap())
        })
    })
    .await;
    let run_id = t
        .host
        .store()
        .read_after(&parent, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RunStarted(r) => Some(r.run_id),
            _ => None,
        })
        .unwrap();
    let caller = goat2_host::api::Caller {
        process_generation: 1,
        thread_id: parent.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    let stopped = t
        .host
        .mcp()
        .thread_stop(
            &caller,
            goat2_host::api::ThreadStopArgs {
                thread_id: child.clone(),
                host: None,
            },
        )
        .await;
    assert!(
        serde_json::to_value(&stopped).unwrap()["status"] == "ok",
        "{:?}",
        serde_json::to_value(&stopped)
    );
    // The stop ends the waiting setup: the preparation settles failed with Retry, and the
    // checkout stays on the card.
    eventually("the stopped preparation settles", 60, || {
        preparation(&t, &child) == Some(WorktreePreparation::Failed)
    })
    .await;
    assert_eq!(
        workspace(&t, &child).worktree_path.as_deref(),
        Some(path.as_str())
    );
    // The stopped preparation does not start the child; retrying it does.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        turns(&t, &child).is_empty(),
        "the stopped child did not start"
    );
    std::fs::write(&gate, "").unwrap();
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
            req_id: "r-retry".into(),
            client_request_id: "retry".into(),
            thread_id: child.clone(),
        })
        .await
        .unwrap();
    eventually("the child runs after retry", 30, || {
        !turns(&t, &child).is_empty()
    })
    .await;
}

#[tokio::test]
async fn stopped_preparation_settles_idle_and_retry_keeps_input() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let ready = dir.path().join("ready");
    let gate = dir.path().join("gate");
    // The setup proves it started (its shell pid, written atomically) before the test stops it.
    gated_setup(
        &root,
        &gate,
        &format!(
            "echo partial >> partial.txt; echo $$ > '{r}.tmp'; mv '{r}.tmp' '{r}'; ",
            r = ready.display()
        ),
        "true",
    );
    let t = open(&data).await;
    let id = start(
        &t,
        "stopped-prep",
        &root,
        strategy(serde_json::json!({
            "type": "worktree", "baseRef": "main", "startFromOrigin": false
        })),
    )
    .await;
    eventually("the setup script runs", 30, || ready.exists()).await;
    let pid: i32 = std::fs::read_to_string(&ready)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let input = t.host.store().fold(&id).unwrap().queued_inputs[0]
        .input_id
        .clone();
    let path = workspace(&t, &id).worktree_path.unwrap();
    let stop: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "stop_thread", "reqId": "stop", "clientRequestId": "stop", "threadId": id
    }))
    .unwrap();
    t.host.command(stop).await.unwrap();
    eventually("the stopped setup settles", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    assert!(!gate.exists());
    // The setup shell is gone: killed with its group and reaped.
    assert!(
        !Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success(),
        "the setup shell survived the stop"
    );
    eventually("the held input is idle", 10, || failed_and_idle(&t, &id)).await;
    assert_eq!(
        t.host.store().fold(&id).unwrap().queued_inputs[0].input_id,
        input
    );
    assert!(turns(&t, &id).is_empty());
    // Retry is the request to continue: it runs the same input in the same checkout.
    std::fs::write(&gate, "").unwrap();
    let retry: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "retry_thread", "reqId": "retry", "clientRequestId": "retry", "threadId": id
    }))
    .unwrap();
    t.host.command(retry).await.unwrap();
    eventually("the original input starts", 30, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(turns(&t, &id), vec![vec![input.to_string()]]);
    assert_eq!(
        workspace(&t, &id).worktree_path.as_deref(),
        Some(path.as_str())
    );
    assert!(Path::new(&path).join("partial.txt").exists());
    t.host.shutdown().await;
}

#[tokio::test]
async fn retry_after_a_failed_setup_continues_in_the_same_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let ok = dir.path().join("ok");
    // The setup leaves an untracked file, then fails until `ok` exists.
    let script = format!(
        "echo partial >> partial.txt; test -f '{}' && echo prepared > .setup-done",
        ok.display()
    );
    let json = serde_json::json!({"scripts": [{"name": "Setup", "command": script,
        "runOnWorktreeCreate": true, "async": false}]});
    std::fs::write(root.join("goat.json"), json.to_string()).unwrap();
    git(&root, &["commit", "-q", "-am", "failing setup"]);
    let t = open(&data).await;
    let generated = start(
        &t,
        "generated",
        &root,
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        ),
    )
    .await;
    let named = start(
        &t,
        "named",
        &root,
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "branch": "feature/x",
            "startFromOrigin": false}),
        ),
    )
    .await;
    let mut first = Vec::new();
    for id in [&generated, &named] {
        eventually("the setup fails", 60, || {
            preparation(&t, id) == Some(WorktreePreparation::Failed)
        })
        .await;
        let ws = workspace(&t, id);
        let failed = events(&t, id).iter().any(|e| {
            matches!(e, LogEvent::ItemCompleted(i)
            if matches!(&i.item.body, TurnItemBody::WorkspacePreparation { can_retry: true,
                reason: Some(PreparationFailureReason::SetupScript), .. }))
        });
        assert!(failed, "a setup failure with Retry");
        // the failed card keeps the worktree it made
        first.push((
            ws.worktree_path.clone().unwrap(),
            ws.branch.clone().unwrap(),
        ));
    }
    assert_eq!(first[1].1, "feature/x");
    assert_eq!(worktrees(&root).len(), 3);
    std::fs::write(&ok, "").unwrap();
    for (n, id) in [&generated, &named].into_iter().enumerate() {
        t.host
            .command(ClientFrame::RetryThread {
                machine: None,
                skip_setup: None,
                expected_run_id: None,
                req_id: format!("r-retry-{n}"),
                client_request_id: format!("retry-{n}"),
                thread_id: id.clone(),
            })
            .await
            .unwrap();
        eventually("the run starts after Retry", 60, || {
            !turns(&t, id).is_empty()
        })
        .await;
        let ws = workspace(&t, id);
        assert_eq!(preparation(&t, id), Some(WorktreePreparation::Ready));
        assert_eq!(
            (ws.worktree_path.unwrap(), ws.branch.unwrap()),
            first[n],
            "the same worktree and branch"
        );
        let path = PathBuf::from(&first[n].0);
        assert_eq!(
            std::fs::read_to_string(path.join("partial.txt")).unwrap(),
            "partial\npartial\n",
            "setup ran again in the same checkout"
        );
        assert_eq!(
            std::fs::read_to_string(path.join(".setup-done")).unwrap(),
            "prepared\n"
        );
    }
    assert_eq!(
        worktrees(&root).len(),
        3,
        "no second worktree: {:?}",
        worktrees(&root)
    );
}

#[tokio::test]
async fn retry_after_a_restart_prepares_with_the_options_the_launch_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let upstream = project(dir.path());
    let ready = dir.path().join("ready");
    let gate = dir.path().join("go");
    gated_setup(
        &upstream,
        &gate,
        &format!("touch '{}'; ", ready.display()),
        "true",
    );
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
    let local_main = git(&clone, &["rev-parse", "main"]);
    // origin moves ahead of the local main: start-from-origin would start elsewhere
    std::fs::write(upstream.join("README.md"), "newer\n").unwrap();
    git(&upstream, &["commit", "-q", "-am", "newer"]);
    git(&upstream, &["push", "-q", remote.to_str().unwrap(), "main"]);
    let t = open(&data).await;
    let id = start(
        &t,
        "options",
        &clone,
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        ),
    )
    .await;
    eventually("the setup script runs", 30, || ready.exists()).await;
    let ws = workspace(&t, &id);
    let (path, branch) = (ws.worktree_path.unwrap(), ws.branch.unwrap());
    t.host.shutdown().await;
    drop(t);
    // the attempt's checkout and branch are gone, so Retry has to make the worktree again
    git(&clone, &["worktree", "remove", "--force", &path]);
    git(&clone, &["branch", "-D", &branch]);
    std::fs::write(&gate, "").unwrap();
    let t = open(&data).await;
    eventually("the interrupted preparation is settled", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    // after a restart no strategy is in memory: Retry must not lock up the thread
    tokio::time::timeout(
        Duration::from_secs(30),
        t.host.command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
            req_id: "r-retry".into(),
            client_request_id: "retry-restart".into(),
            thread_id: id.clone(),
        }),
    )
    .await
    .expect("Retry answers")
    .unwrap();
    eventually("the run starts after Retry", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    let ws = workspace(&t, &id);
    assert_eq!(ws.preparation, Some(WorktreePreparation::Ready));
    let head = git(
        Path::new(&ws.worktree_path.unwrap()),
        &["rev-parse", "HEAD"],
    );
    assert_eq!(
        head, local_main,
        "startFromOrigin: false survived the restart"
    );
    assert!(
        !data
            .join("worktree-launch")
            .read_dir()
            .unwrap()
            .any(|_| true),
        "the saved launch is dropped once ready"
    );
}

fn prepare_request(root: &Path, data: &Path) -> goat2_host::worktree::prepare::PrepareRequest {
    goat2_host::worktree::prepare::PrepareRequest {
        project_title: "project".into(),
        project_root: root.to_path_buf(),
        strategy: strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        ),
        default_dir: data.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: goat2_host::worktree::setup_script::default_shell(),
        extras: Default::default(),
        resume: None,
        planned_branch: None,
    }
}

#[tokio::test]
async fn a_worktree_found_only_by_the_planned_branch_is_never_adopted() {
    use goat2_host::worktree::git::Git;
    use goat2_host::worktree::prepare::prepare_with;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    // The attempt recorded goat/planned and stopped; a checkout of goat/planned exists that
    // this attempt never recorded as made (unfinished, or made by another process).
    let path = data.join("worktrees").join("project").join("planned-1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "goat/planned",
            path.to_str().unwrap(),
            "main",
        ],
    );
    let mut req = prepare_request(&root, &data);
    req.planned_branch = Some("goat/planned".into());
    let failure = prepare_with(&Git::default(), &req, &|_| Ok(()))
        .await
        .expect_err("not adopted");
    assert_eq!(failure.reason, PreparationFailureReason::BranchConflict);
    assert!(failure.can_retry);
    assert!(
        failure
            .error
            .contains(path.file_name().unwrap().to_str().unwrap()),
        "{}",
        failure.error
    );
    assert!(!path.join(".setup-done").exists(), "no setup ran in it");
    assert_eq!(worktrees(&root).len(), 2, "no second worktree");
}

#[tokio::test]
async fn a_recorded_checkout_left_locked_by_a_dead_process_is_continued() {
    use goat2_host::worktree::git::Git;
    use goat2_host::worktree::prepare::{CreatedCheckout, prepare_with};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    approve_goat_json_setup(&data, &root);
    // Recorded as created, then the process died before it released its creation lock.
    let path = data.join("worktrees").join("project").join("made-1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "goat/made",
            path.to_str().unwrap(),
            "main",
        ],
    );
    git(
        &root,
        &[
            "worktree",
            "lock",
            "--reason",
            "goat2-create-999999-dead",
            path.to_str().unwrap(),
        ],
    );
    let mut req = prepare_request(&root, &data);
    req.planned_branch = Some("goat/made".into());
    req.resume = Some(CreatedCheckout {
        path: path.to_string_lossy().into_owned(),
        branch: "goat/made".into(),
    });
    let prepared = prepare_with(&Git::default(), &req, &|_| Ok(()))
        .await
        .expect("continued in the recorded checkout");
    assert_eq!(
        Path::new(&prepared.workspace.worktree_path.unwrap())
            .canonicalize()
            .unwrap(),
        path.canonicalize().unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(path.join(".setup-done")).unwrap(),
        "prepared\n"
    );
    let list = worktrees(&root);
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(
        list.iter().all(|(_, locked)| !locked),
        "the dead lock is recovered: {list:?}"
    );
}

#[tokio::test]
async fn a_checkout_made_by_someone_else_just_before_creation_is_refused() {
    use goat2_host::worktree::git::Git;
    use goat2_host::worktree::prepare::{PrepareProgress, prepare_with};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let mut req = prepare_request(&root, &data);
    req.strategy = strategy(serde_json::json!({"type": "worktree", "baseRef": "main",
        "branch": "feature/race", "startFromOrigin": false}));
    // The folder create_worktree would generate for feature/race.
    let common = git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let target = data.join("worktrees").join("project").join(
        goat2_host::worktree::names::generated_worktree_name("feature/race", &common),
    );
    // Between preparation's own check and create_worktree (the planned record is written
    // there), another process checks the branch out into exactly that folder.
    let racer = {
        let (root, target) = (root.clone(), target.clone());
        move |p: PrepareProgress| {
            if let PrepareProgress::Planned { branch } = p {
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                git(
                    &root,
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "-b",
                        &branch,
                        target.to_str().unwrap(),
                        "main",
                    ],
                );
            }
            Ok(())
        }
    };
    let failure = prepare_with(&Git::default(), &req, &racer)
        .await
        .expect_err("someone else's checkout is not continued");
    assert_eq!(
        failure.reason,
        PreparationFailureReason::BranchConflict,
        "{}",
        failure.error
    );
    assert!(
        failure.error.contains("did not make for this launch"),
        "{}",
        failure.error
    );
    assert!(!target.join(".setup-done").exists(), "no setup ran in it");
    assert_eq!(
        worktrees(&root).len(),
        2,
        "only the other process's checkout"
    );
}

#[tokio::test]
async fn a_draft_thread_gets_its_worktree_from_its_first_message() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    approve_goat_json_setup(&data, &root);
    let t = open(&data).await;
    // A draft: the thread exists, no message and no workspace yet.
    let id = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-draft".into(),
            client_request_id: "draft".into(),
            kind: ThreadKind::User,
            title: Some("draft".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: None,
            mode: None,
            workspace_strategy: None,
            machine: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let send = |key: &str, ws: Option<WorkspaceStrategy>| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: format!("message {key}"),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: ws,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    let ws = || {
        Some(strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        ))
    };
    t.host.command(send("first", ws())).await.unwrap();
    eventually("the run starts in the new worktree", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    let workspace = workspace(&t, &id);
    assert_eq!(workspace.preparation, Some(WorktreePreparation::Ready));
    let path = PathBuf::from(workspace.worktree_path.unwrap());
    assert!(
        path.starts_with(data.join("worktrees")),
        "{}",
        path.display()
    );
    assert_eq!(
        std::fs::read_to_string(path.join(".setup-done")).unwrap(),
        "prepared\n"
    );
    // Later sends cannot choose another workspace.
    let refused = t.host.command(send("second", ws())).await.unwrap_err();
    assert!(
        format!("{refused:?}").contains("chosen with a thread's first message"),
        "{refused:?}"
    );
    // A thread whose first message chose no workspace has a message and no workspace: refused.
    let plain = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-plain".into(),
            client_request_id: "plain".into(),
            kind: ThreadKind::User,
            title: Some("plain".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            machine: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(t.host.store().card(&plain).unwrap().workspace.is_none());
    let refused = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-plain-2".into(),
            client_request_id: "plain-2".into(),
            thread_id: plain.clone(),
            text: "now in a worktree".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: ws(),
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("chosen with a thread's first message"),
        "{refused:?}"
    );
    assert!(t.host.store().card(&plain).unwrap().workspace.is_none());
}

#[tokio::test]
async fn a_first_send_refused_after_its_workspace_was_recorded_can_be_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    approve_goat_json_setup(&data, &root);
    let t = open(&data).await;
    let id = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-draft".into(),
            client_request_id: "draft".into(),
            kind: ThreadKind::User,
            title: Some("draft".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            project_id: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: None,
            mode: None,
            workspace_strategy: None,
            machine: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let ws = |json: serde_json::Value| Some(strategy(json));
    let worktree =
        serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false});
    let send = |key: &str, w: Option<WorkspaceStrategy>| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: format!("message {key}"),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: w,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    // send_input refuses a message over 64 KB after the workspace was recorded.
    let first = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-first".into(),
            client_request_id: "first".into(),
            thread_id: id.clone(),
            text: "x".repeat(70 * 1024),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: ws(worktree.clone()),
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await;
    assert!(
        format!("{first:?}").contains("larger than 64 KB"),
        "{first:?}"
    );
    assert!(
        workspace(&t, &id).preparation.is_some(),
        "the workspace was recorded"
    );
    // Another strategy is still refused; the same one is the retry and goes through.
    let other = t
        .host
        .command(send("other", ws(serde_json::json!({"type": "root"}))))
        .await
        .unwrap_err();
    assert!(
        format!("{other:?}").contains("chosen with a thread's first message"),
        "{other:?}"
    );
    t.host.command(send("again", ws(worktree))).await.unwrap();
    eventually("the run starts in the worktree", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Ready));
    assert_eq!(
        git(&root, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        2
    );
}

#[tokio::test]
async fn start_thread_in_a_project_starts_in_its_folder_refuses_unknown_or_archived_and_dedupes_by_project()
 {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let entry = |id: &str, archived: Option<&str>| {
        serde_json::json!({
            "id": id, "title": id, "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": archived, "deletedAt": null
        })
    };
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [
            entry("p-live", None),
            entry("p-old", Some("2026-11-30T01:00:00.000Z")),
        ]})
        .to_string(),
    )
    .unwrap();
    let pid = |s: &str| -> goat2_contracts::ProjectId {
        serde_json::from_value(serde_json::json!(s)).unwrap()
    };
    let frame = |key: &str, project: Option<&str>| ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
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
        cwd: None,
        text: Some("project work".into()),
        mode: None,
        workspace_strategy: None,
        machine: None,
        project_id: project.map(pid),
    };
    let t = open(&data).await;
    let id = t
        .host
        .command(frame("in-project", Some("p-live")))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let card = t.host.store().card(&id).unwrap();
    assert_eq!(card.project_id, Some(pid("p-live")));
    assert_eq!(
        PathBuf::from(&card.engine.cwd),
        root,
        "the project's folder by default"
    );
    for (project, reason) in [
        ("p-none", "project_not_found"),
        ("p-old", "project_archived"),
    ] {
        let refused = t
            .host
            .command(frame(&format!("k-{project}"), Some(project)))
            .await
            .unwrap_err();
        assert!(format!("{refused:?}").contains(reason), "{refused:?}");
    }
    eventually("the first input is in", 30, || {
        events(&t, &id)
            .iter()
            .any(|e| e.type_tag() == "input.accepted")
    })
    .await;
    // After a restart a resend is matched from the log: dropping the project is not this start.
    t.host.shutdown().await;
    drop(t);
    let t = open(&data).await;
    let same = t
        .host
        .command(frame("in-project", Some("p-live")))
        .await
        .unwrap();
    assert_eq!(
        same.thread_id,
        Some(id.clone()),
        "the same start is replayed"
    );
    let other = t.host.command(frame("in-project", None)).await;
    assert!(
        other.is_err() || other.as_ref().unwrap().thread_id != Some(id.clone()),
        "a resend without the project must not replay the project's start: {other:?}"
    );
}

#[tokio::test]
async fn a_branch_that_cannot_be_recorded_makes_no_worktree() {
    use goat2_host::worktree::git::Git;
    use goat2_host::worktree::prepare::{PrepareProgress, prepare_with};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let req = prepare_request(&root, &data);
    let refuse = |p: PrepareProgress| match p {
        PrepareProgress::Planned { .. } => Err(std::io::Error::other("disk full")),
        PrepareProgress::Created(_) => Ok(()),
        PrepareProgress::SnapshotConsumed { .. } => Ok(()),
    };
    let failure = prepare_with(&Git::default(), &req, &refuse)
        .await
        .expect_err("refused before git");
    assert!(failure.can_retry);
    assert!(failure.error.contains("disk full"), "{}", failure.error);
    assert_eq!(worktrees(&root).len(), 1);
}

#[tokio::test]
async fn a_launch_that_cannot_be_saved_fails_the_start_and_an_unreadable_one_fails_retry() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    std::fs::write(
        root.join("goat.json"),
        r#"{"scripts":[{"name":"Setup","command":"exit 3","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    git(&root, &["commit", "-q", "-am", "failing setup"]);
    let t = open(&data).await;
    let ws = || {
        strategy(
            serde_json::json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false}),
        )
    };
    let id = start(&t, "fails", &root, ws()).await;
    eventually("the setup fails", 60, || {
        preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let launch_dir = data.join("worktree-launch");
    let file = std::fs::read_dir(&launch_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&file, "not json").unwrap();
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
            req_id: "r-retry".into(),
            client_request_id: "retry-corrupt".into(),
            thread_id: id.clone(),
        })
        .await
        .unwrap();
    eventually("the unreadable launch is reported", 30, || {
        events(&t, &id).iter().any(|e| {
            matches!(e, LogEvent::ItemCompleted(i)
            if matches!(&i.item.body, TurnItemBody::WorkspacePreparation { error, .. }
                if error.contains("saved worktree launch cannot be read")))
        })
    })
    .await;
    assert!(turns(&t, &id).is_empty());
    // A start whose launch cannot be saved is refused instead of losing its options, and never
    // leaves an orphan root-backed thread behind.
    let cards_before = t.host.store().cards().len();
    std::fs::remove_dir_all(&launch_dir).unwrap();
    std::fs::write(&launch_dir, "a file where the folder goes").unwrap();
    let refused = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-nosave".into(),
            client_request_id: "nosave".into(),
            kind: ThreadKind::User,
            title: Some("nosave".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: Some("work".into()),
            mode: None,
            workspace_strategy: Some(ws()),
            machine: None,
            project_id: None,
        })
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(
        t.host.store().cards().len(),
        cards_before,
        "failed launch save must not leave an orphan thread card"
    );
}

#[tokio::test]
async fn start_thread_worktree_publishes_initial_preparing_card_without_effective_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let (_, rx) = t.host.store().subscribe_cards(None);
    let reply = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-init-wt".into(),
            client_request_id: "init-wt".into(),
            kind: ThreadKind::User,
            title: Some("init-wt".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.to_string_lossy().into_owned()),
            text: None,
            mode: None,
            workspace_strategy: Some(strategy(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "startFromOrigin": false
            }))),
            machine: None,
            project_id: None,
        })
        .await
        .unwrap();
    let id = reply.thread_id.expect("thread id");
    // The VERY FIRST published card update must already carry Preparing and omit effective_cwd.
    let first_card = match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
        StoreCardUpdate::Changed(card) => *card,
        other => panic!("expected initial card update, got {other:?}"),
    };
    assert_eq!(first_card.id, id);
    let ws = first_card
        .workspace
        .as_ref()
        .expect("initial published card must already carry workspace");
    assert_eq!(ws.mode, goat2_contracts::ThreadEnvMode::Worktree);
    assert_eq!(ws.preparation, Some(WorktreePreparation::Preparing));
    assert_eq!(
        first_card.effective_cwd, None,
        "initial published preparing worktree card must never advertise project root"
    );
    // And seq 1 (ThreadCreated) itself carries the preparing workspace.
    let evs = events(&t, &id);
    assert!(matches!(
        evs.first(),
        Some(LogEvent::ThreadCreated(created))
            if created
                .workspace
                .as_ref()
                .is_some_and(|w| w.preparation == Some(WorktreePreparation::Preparing))
    ));
}

#[tokio::test]
async fn create_cache_write_failure_preserves_saved_launch_across_host_restart() {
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
    let local_main = git(&clone, &["rev-parse", "main"]);
    // Advance origin/main ahead of local main so startFromOrigin: false vs true picks a different commit.
    std::fs::write(upstream.join("README.md"), "origin-ahead\n").unwrap();
    git(&upstream, &["commit", "-q", "-am", "origin-ahead"]);
    git(&upstream, &["push", "-q", remote.to_str().unwrap(), "main"]);

    let _ = goat2_host::worktree::handles::TEST_RUNNER.set(quiet_lsof);
    let (store, _) = LaneAStore::open(&data).unwrap();
    let store = Arc::new(store);
    let fake = FakeEngine::new(FakeScript::default());
    let stall = StallRecorder::open(&data).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into()).with_worktree_runtime(
            std::sync::Arc::new(goat2_host::worktree::WorktreeRuntimeDispatch),
        )
    };
    let host = Host::open(opts, store.clone(), Arc::new(fake), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // Inject a cache-write failure: ThreadCreated commits to goat.jsonl, then persist fails.
    goat2_thread_store::testing::set_faults(
        store.raw_store(),
        goat2_thread_store::Faults {
            fail_cache_writes: true,
            ..Default::default()
        },
    );
    let err = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-cache-fail".into(),
            client_request_id: "cache-fail".into(),
            kind: ThreadKind::User,
            title: Some("cache-fail".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(clone.to_string_lossy().into_owned()),
            text: Some("work".into()),
            mode: None,
            workspace_strategy: Some(strategy(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "startFromOrigin": false
            }))),
            machine: None,
            project_id: None,
        })
        .await;
    assert!(err.is_err(), "expected cache-write error, got {err:?}");

    // Clear fault and restart the host cleanly.
    goat2_thread_store::testing::set_faults(
        store.raw_store(),
        goat2_thread_store::Faults::default(),
    );
    host.shutdown().await;
    drop(host);
    drop(store);

    approve_goat_json_setup(&data, &clone);
    let restarted = open(&data).await;
    let user_cards: Vec<_> = restarted
        .host
        .store()
        .cards()
        .into_iter()
        .filter(|c| c.kind == ThreadKind::User)
        .collect();
    assert_eq!(
        user_cards.len(),
        1,
        "restart must recover the committed user thread"
    );
    let recovered = &user_cards[0];
    let id = recovered.id.clone();
    assert_eq!(recovered.title, "cache-fail");
    assert_eq!(recovered.effective_cwd, None);

    let saved = goat2_host::worktree::wiring::load_launch(&data, &id)
        .unwrap()
        .expect("saved launch must survive a post-commit cache-write error");
    assert_eq!(
        saved.strategy,
        strategy(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "startFromOrigin": false
        }))
    );

    // Retry must use the preserved startFromOrigin: false option (local_main, not origin/main).
    eventually("interrupted preparation settles to Failed", 30, || {
        preparation(&restarted, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    restarted
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-retry-cache-fail".into(),
            client_request_id: "retry-cache-fail".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap();
    // The failed StartThread returned before queuing its first input; sending one now triggers
    // preparation from the preserved saved launch.
    restarted
        .host
        .command(ClientFrame::SendInput {
            req_id: "r-send-cache-fail".into(),
            client_request_id: "send-cache-fail".into(),
            thread_id: id.clone(),
            text: "work".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            machine: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("retried worktree becomes Ready", 60, || {
        preparation(&restarted, &id) == Some(WorktreePreparation::Ready)
    })
    .await;
    let wt = workspace(&restarted, &id).worktree_path.unwrap();
    assert_eq!(
        git(Path::new(&wt), &["rev-parse", "HEAD"]),
        local_main,
        "recovered launch must honor startFromOrigin: false instead of fetching origin/main"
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

// C5-39 list_worktrees: a project's worktrees with their threads, a reserved read that scans
// again on each identical request.
#[tokio::test]
async fn list_worktrees_answers_the_project_worktrees_with_their_threads() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-list", "title": "p-list", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let id = start(
        &t,
        "list-wt",
        &root,
        strategy(serde_json::json!({"type":"worktree","baseRef":"HEAD"})),
    )
    .await;
    eventually("worktree ready", 30, || {
        preparation(&t, &id) == Some(WorktreePreparation::Ready)
    })
    .await;
    // The inventory answers real paths (realpath, as v1 WorktreeHolderGuard).
    let wt = std::fs::canonicalize(workspace(&t, &id).worktree_path.unwrap())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let list = |req: &str| ClientFrame::ListWorktrees {
        req_id: req.into(),
        client_request_id: "list-key".into(),
        repo: None,
    };
    let first = t.host.command(list("l1")).await.unwrap();
    let inventory = first.worktree_inventory.expect("an inventory");
    assert!(!inventory.truncated);
    let row = inventory
        .worktrees
        .iter()
        .find(|r| r.path.as_str() == wt)
        .unwrap_or_else(|| panic!("{wt} listed: {inventory:?}"));
    assert!(row.managed && !row.main);
    assert_eq!(row.project_id.as_ref().map(|p| p.as_str()), Some("p-list"));
    assert_eq!(row.threads.len(), 1);
    assert_eq!(row.threads[0].thread_id, id);
    let main = inventory.worktrees.iter().find(|r| r.main).unwrap();
    assert_eq!(main.path.as_str(), root.to_string_lossy());
    // The same key scans again (no replay): a file made since shows up as a change.
    std::fs::write(std::path::Path::new(&wt).join("new.txt"), "x").unwrap();
    let again = t
        .host
        .command(list("l2"))
        .await
        .unwrap()
        .worktree_inventory
        .unwrap();
    let row = again
        .worktrees
        .iter()
        .find(|r| r.path.as_str() == wt)
        .unwrap();
    assert_eq!(row.dirty_count.as_ref().map(|n| n.0), Some(1));
}

// C5-39 remove_worktree: v1 removeChecked refusals on fresh facts, the owner's snapshot +
// rename-to-trash removal, passing refusals that rerun on the same key, and branch deletion.
#[tokio::test]
async fn remove_worktree_refuses_what_v1_refuses_and_removes_with_a_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-rm", "title": "p-rm", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let add = |name: &str| {
        let path = wt_dir.join(name);
        git(
            &root,
            &["worktree", "add", "-q", "-b", name, &path.to_string_lossy()],
        );
        path.canonicalize().unwrap()
    };
    let clean = add("rm-clean");
    let dirty = add("rm-dirty");
    std::fs::write(dirty.join("notes.txt"), "draft").unwrap();
    let remove =
        |key: &str, path: &Path, force: bool, delete_branch: bool| ClientFrame::RemoveWorktree {
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            path: Some(goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap()),
            thread_id: None,
            machine: None,
            force: force.then_some(true),
            delete_branch: delete_branch.then_some(true),
            delete_unsaved_branch: None,
        };

    // The main checkout and a folder that is no worktree are refused.
    let e = t
        .host
        .command(remove("rm-main", &root, true, false))
        .await
        .unwrap_err();
    assert_eq!(e.reason, "main_checkout", "{e:?}");
    let e = t
        .host
        .command(remove(
            "rm-none",
            &dir.path().join("elsewhere"),
            false,
            false,
        ))
        .await
        .unwrap_err();
    assert_eq!(e.reason, "not_a_worktree", "{e:?}");

    // Unsaved work is refused without force; the refusal passes, so the same key runs again once
    // the work is saved.
    let e = t
        .host
        .command(remove("rm-dirty", &dirty, false, false))
        .await
        .unwrap_err();
    assert_eq!(e.reason, "unsaved_work", "{e:?}");
    assert!(dirty.join("notes.txt").exists());
    git(&dirty, &["add", "notes.txt"]);
    git(
        &dirty,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "keep",
        ],
    );
    git(&root, &["branch", "-q", "keep-copy", "rm-dirty"]);
    let done = t
        .host
        .command(remove("rm-dirty", &dirty, false, false))
        .await
        .unwrap();
    let removal = done.worktree_removal.expect("a removal");
    assert!(removal.removed && !removal.branch_deleted);
    assert!(!dirty.exists());
    assert_eq!(
        git(&root, &["branch", "--list", "rm-dirty"]).trim(),
        "rm-dirty"
    );

    // A clean worktree with its branch deleted (its commits are on main).
    let done = t
        .host
        .command(remove("rm-clean", &clean, false, true))
        .await
        .unwrap();
    let removal = done.worktree_removal.unwrap();
    assert!(removal.removed && removal.branch_deleted, "{removal:?}");
    assert!(
        removal.notes.iter().any(|n| n.0.contains("snapshot")),
        "{removal:?}"
    );
    assert!(!clean.exists());
    assert_eq!(git(&root, &["branch", "--list", "rm-clean"]).trim(), "");
    assert!(!git(&root, &["worktree", "list"]).contains("rm-clean"));

    // A forced removal of unsaved work keeps it in a snapshot.
    let forced = add("rm-forced");
    std::fs::write(forced.join("draft.txt"), "unsaved").unwrap();
    let done = t
        .host
        .command(remove("rm-forced", &forced, true, false))
        .await
        .unwrap();
    let removal = done.worktree_removal.unwrap();
    assert!(
        removal.notes.iter().any(|n| n.0.starts_with("Forced past")),
        "{removal:?}"
    );
    let snapshot = removal
        .notes
        .iter()
        .find_map(|n| {
            n.0.strip_prefix("A snapshot was saved as ")
                .map(|r| r.trim_end_matches('.').to_string())
        })
        .expect("snapshot note");
    assert_eq!(
        git(&root, &["show", &format!("{snapshot}:draft.txt")]).trim(),
        "unsaved"
    );
}

// cc-03 P2s and lane E P2 on 251d33ddf0d: v1 branchBlocker's default-branch refusal, deleteBranch
// decided on saved commits (v1 saved), and a removal answered from its durable receipt after a
// restart.
#[tokio::test]
async fn remove_worktree_keeps_the_default_branch_and_answers_a_retry_from_its_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-rf", "title": "p-rf", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let remove =
        |key: &str, path: &Path, force: bool, delete_branch: bool| ClientFrame::RemoveWorktree {
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            path: Some(goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap()),
            thread_id: None,
            machine: None,
            force: force.then_some(true),
            delete_branch: delete_branch.then_some(true),
            delete_unsaved_branch: delete_branch.then_some(true),
        };
    {
        let t = open(&data).await;
        // A linked worktree on main (the main checkout moved to another branch): deleting main is
        // refused whatever the flags (no remote: main/master count as the default, v1).
        git(&root, &["checkout", "-q", "-b", "side"]);
        let on_main = wt_dir.join("on-main");
        git(
            &root,
            &["worktree", "add", "-q", &on_main.to_string_lossy(), "main"],
        );
        let e = t
            .host
            .command(remove(
                "rf-main",
                &on_main.canonicalize().unwrap(),
                true,
                true,
            ))
            .await
            .unwrap_err();
        assert_eq!(e.reason, "default_branch", "{e:?}");
        assert!(on_main.exists());
        assert!(git(&root, &["branch", "--list", "main"]).contains("main"));

        // Dirty, forced, deleteBranch: its commits are on main (saved), so the branch goes even
        // though the folder had unsaved changes (v1 decides on saved, not on dirtiness).
        let feature = wt_dir.join("feature");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                &feature.to_string_lossy(),
                "main",
            ],
        );
        let feature = feature.canonicalize().unwrap();
        std::fs::write(
            data.join("feature-path"),
            feature.to_string_lossy().as_bytes(),
        )
        .unwrap();
        std::fs::write(feature.join("scratch.txt"), "dirty").unwrap();
        let done = t
            .host
            .command(remove("rf-feature", &feature, true, true))
            .await
            .unwrap()
            .worktree_removal
            .unwrap();
        assert!(done.removed && done.branch_deleted, "{done:?}");
        assert!(!feature.exists());
        t.host.shutdown().await;
    }
    // After a restart the same key answers the same removal, not not_a_worktree; another removal
    // under that key is a conflict.
    let t = open(&data).await;
    // The client resends the same frame (the same path text).
    let feature =
        std::path::PathBuf::from(std::fs::read_to_string(data.join("feature-path")).unwrap());
    let again = t
        .host
        .command(remove("rf-feature", &feature, true, true))
        .await;
    let again = match again {
        Ok(v) => v.worktree_removal.unwrap(),
        Err(e) => panic!("replayed from the receipt: {e:?}"),
    };
    assert!(again.removed && again.branch_deleted);
    let e = t
        .host
        .command(remove("rf-feature", &wt_dir.join("other"), false, false))
        .await
        .unwrap_err();
    assert_eq!(e.reason, "idempotency_conflict", "{e:?}");
}

// lane E / cc-03 P2 on fe123ccde44: a pending receipt written before the folder moves replays
// unknown_outcome for its key (a host that stopped mid-removal), and a refusal before the move
// leaves no receipt, so its retry runs again.
#[tokio::test]
async fn a_removal_cut_off_after_its_pending_receipt_replays_unknown() {
    use goat2_host::worktree::remove_host::{Receipt, find_receipt, record_receipt};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-pe", "title": "p-pe", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let wt = data.join("worktrees").join("project").join("pe-dirty");
    std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "pe-dirty",
            &wt.to_string_lossy(),
        ],
    );
    let wt = wt.canonicalize().unwrap();
    std::fs::write(wt.join("draft.txt"), "unsaved").unwrap();
    let frame = |key: &str| ClientFrame::RemoveWorktree {
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        path: Some(goat2_contracts::ProjectText::parse(&wt.to_string_lossy()).unwrap()),
        thread_id: None,
        machine: None,
        force: None,
        delete_branch: None,
        delete_unsaved_branch: None,
    };
    // Refused before the move: no receipt is kept.
    let e = t.host.command(frame("pe-refused")).await.unwrap_err();
    assert_eq!(e.reason, "unsaved_work");
    assert!(find_receipt(&data, "pe-refused").unwrap().is_none());

    // A host that stopped after the pending receipt and before the outcome: the same frame (the
    // arguments the pending receipt holds) replays unknown and does not run again.
    let args = serde_json::json!([wt.to_string_lossy(), null, null, null, null]).to_string();
    record_receipt(
        &data,
        Receipt {
            key: "pe-cut".into(),
            args,
            at_ms: goat2_host::worktree::snapshot::now_ms(),
            removal: None,
            unknown: Some("pending".into()),
        },
    )
    .unwrap();
    let e = t.host.command(frame("pe-cut")).await.unwrap_err();
    assert_eq!(e.reason, "unknown_outcome", "{e:?}");
    assert!(wt.join("draft.txt").exists(), "nothing ran again");
}

// lane E P2 on the removal ordering: a preparation's setup script holds the checkout shared, so it
// never runs in a folder a cleanup is removing (refused, with Retry), and runs once it is free.
#[tokio::test]
async fn a_preparation_waits_while_a_cleanup_holds_its_checkout() {
    use goat2_host::worktree::git::Git;
    use goat2_host::worktree::prepare::{CreatedCheckout, prepare_with};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    approve_goat_json_setup(&data, &root);
    let path = data.join("worktrees").join("project").join("held-1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "goat/held",
            path.to_str().unwrap(),
            "main",
        ],
    );
    let mut req = prepare_request(&root, &data);
    req.planned_branch = Some("goat/held".into());
    req.resume = Some(CreatedCheckout {
        path: path.to_string_lossy().into_owned(),
        branch: "goat/held".into(),
    });
    let cleanup = goat2_host::worktree::lease::try_lease(&path).unwrap();
    let refused = prepare_with(&Git::default(), &req, &|_| Ok(()))
        .await
        .expect_err("refused while the cleanup holds the checkout");
    assert!(refused.can_retry);
    assert!(
        refused.error.contains("being cleaned up"),
        "{}",
        refused.error
    );
    assert!(
        !path.join(".setup-done").exists(),
        "the setup script did not run"
    );
    drop(cleanup);
    prepare_with(&Git::default(), &req, &|_| Ok(()))
        .await
        .expect("prepared once the checkout is free");
    assert_eq!(
        std::fs::read_to_string(path.join(".setup-done")).unwrap(),
        "prepared\n"
    );
}

// cc-02 P3 on a0189149ff7: list_worktrees' snapshot rows (after a removal) and its truncation of a
// path the row type cannot carry unchanged (a trailing space).
#[tokio::test]
async fn list_worktrees_shows_snapshots_and_flags_what_it_leaves_out() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-ls", "title": "p-ls", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let gone = wt_dir.join("ls-gone");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "ls-gone",
            &gone.to_string_lossy(),
        ],
    );
    let gone = gone.canonicalize().unwrap();
    std::fs::write(gone.join("draft.txt"), "unsaved").unwrap();
    let removed = t
        .host
        .command(ClientFrame::RemoveWorktree {
            req_id: "r-ls".into(),
            client_request_id: "ls-remove".into(),
            path: Some(goat2_contracts::ProjectText::parse(&gone.to_string_lossy()).unwrap()),
            thread_id: None,
            machine: None,
            force: Some(true),
            delete_branch: None,
            delete_unsaved_branch: None,
        })
        .await
        .unwrap();
    assert!(removed.worktree_removal.unwrap().removed);
    let spaced = wt_dir.join("ls-spaced ");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "ls-spaced",
            &spaced.to_string_lossy(),
        ],
    );
    let list = t
        .host
        .command(ClientFrame::ListWorktrees {
            req_id: "l".into(),
            client_request_id: "ls-list".into(),
            repo: None,
        })
        .await
        .unwrap()
        .worktree_inventory
        .unwrap();
    assert!(list.truncated, "the spaced path is left out and said so");
    assert!(
        !list
            .worktrees
            .iter()
            .any(|r| r.path.as_str().contains("ls-spaced"))
    );
    let snapshot = list
        .snapshots
        .iter()
        .find(|s| s.snapshot.worktree_path.0 == gone.to_string_lossy())
        .expect("the removed worktree's snapshot is listed");
    assert!(
        snapshot
            .snapshot
            .snapshot_ref
            .0
            .starts_with("refs/goat/snapshots/")
    );
    assert!(snapshot.restored_at.is_none());
}

// P5-W A2b: the cleanup run plans with the rules, previews first (nothing removed), removes after
// confirm with a snapshot, and keeps a worktree no thread uses that changed within the hour.
#[tokio::test]
async fn storage_cleanup_previews_first_then_removes_after_confirm() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-sc", "title": "p-sc", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    // A worktree no thread names is aged by its newest change (folder, files a few levels down and
    // its Git admin files), so an "old" one is backdated throughout.
    let backdate = |path: &Path, name: &str| {
        let admin = root.join(".git").join("worktrees").join(name);
        let status = std::process::Command::new("find")
            .arg(path)
            .arg(&admin)
            .args(["-exec", "touch", "-h", "-t", "202601010000", "{}", "+"])
            .status()
            .unwrap();
        assert!(status.success());
    };
    let add = |name: &str, old: bool| {
        let path = wt_dir.join(name);
        git(
            &root,
            &["worktree", "add", "-q", "-b", name, &path.to_string_lossy()],
        );
        if old {
            backdate(&path, name);
        }
        path.canonicalize().unwrap()
    };
    let stale = add("sc-stale", true);
    let dirty = add("sc-dirty", false);
    std::fs::write(dirty.join("draft.txt"), "unsaved").unwrap();
    backdate(&dirty, "sc-dirty");
    let fresh = add("sc-fresh", false);
    let frame = |v: serde_json::Value| -> ClientFrame { serde_json::from_value(v).unwrap() };
    t.host
        .command(frame(serde_json::json!({"type":"update_settings","reqId":"s","clientRequestId":"sc-settings",
            "worktreeCleanup":{"mode":"custom","rules":{"worktreeAfterDays":null,"worktreeKeepRecent":null,
            "worktreeOnDelete":true,"worktreeOnMerge":false,"worktreeOnArchive":false,"worktreeSnapshotChanges":true}}})))
        .await
        .unwrap();

    // First run: a preview, nothing removed.
    let report = t
        .host
        .command(frame(serde_json::json!({"type":"run_storage_cleanup","reqId":"r1","clientRequestId":"sc-run-1"})))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("a report");
    let preview = report
        .worktree_preview
        .clone()
        .expect("a first-run preview");
    assert_eq!(preview.planned_count, 2, "{report:?}");
    assert!(stale.exists() && dirty.exists());
    let entry = |r: &goat2_contracts::storage_cleanup::StorageCleanupReport, p: &Path| {
        r.entries
            .iter()
            .find(|e| e.path.as_ref().map(|x| x.0.as_str()) == Some(&*p.to_string_lossy()))
            .cloned()
            .unwrap_or_else(|| panic!("{} in {r:?}", p.display()))
    };
    assert_eq!(entry(&report, &stale).planned, Some(true));
    assert!(
        entry(&report, &fresh)
            .reason
            .0
            .contains("less than an hour")
    );

    let respond = |key: &str, response: &str| {
        frame(
            serde_json::json!({"type":"respond_worktree_cleanup_preview","reqId":key,
            "clientRequestId":key,"previewId":preview.id.0,"response":response}),
        )
    };
    let set_preview = |key: &str, on: bool| {
        frame(
            serde_json::json!({"type":"update_settings","reqId":key,"clientRequestId":key,
            "storageCleanup":{"worktreeCleanupPreview":on}}),
        )
    };

    // Preview off: a response changes nothing (v1 storageCleanup.ts:1083).
    t.host.command(set_preview("sc-off", false)).await.unwrap();
    let report = t
        .host
        .command(respond("sc-seen-off", "seen"))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("the latest report");
    let shown = report
        .worktree_preview
        .clone()
        .expect("still the first preview");
    assert!(shown.seen_at.is_none(), "{report:?}");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(data.join("worktree-cleanup-preview.json")).unwrap())
            .unwrap();
    assert!(saved["seenAt"].is_null(), "{saved}");
    t.host.command(set_preview("sc-on", true)).await.unwrap();

    // Seen: the preview is republished with its start time, and nothing is removed yet
    // (v1 storageCleanup.ts:1093-1094).
    let mut sub = t.host.watch_storage_cleanup();
    sub.borrow_and_update();
    let report = t
        .host
        .command(respond("sc-seen", "seen"))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("the republished report");
    let shown = report
        .worktree_preview
        .clone()
        .expect("the preview, now seen");
    assert_eq!(shown.id, preview.id);
    assert!(
        shown.seen_at.is_some() && shown.activates_at.is_some(),
        "{report:?}"
    );
    assert_eq!(report.counts.removed, 0, "{report:?}");
    assert!(stale.exists() && dirty.exists());
    assert!(sub.has_changed().unwrap(), "the seen report is published");
    let published = sub.borrow_and_update().clone().expect("a published report");
    assert!(
        published
            .worktree_preview
            .as_ref()
            .and_then(|p| p.seen_at.clone())
            .is_some()
    );

    // A repeated seen changes nothing and runs no sweep (lane E P3): nothing new is published.
    let again = t
        .host
        .command(respond("sc-seen-again", "seen"))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("the latest report");
    assert_eq!(again.started_at, published.started_at, "{again:?}");
    assert!(
        !sub.has_changed().unwrap(),
        "no sweep after a repeated seen"
    );

    // Confirm: the planned worktrees go, each with a snapshot; the fresh one stays.
    let report = t
        .host
        .command(frame(
            serde_json::json!({"type":"respond_worktree_cleanup_preview","reqId":"r2",
            "clientRequestId":"sc-confirm","previewId":preview.id.0,"response":"confirm"}),
        ))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("the run's report");
    assert!(report.worktree_preview.is_none(), "{report:?}");
    assert_eq!(report.counts.removed, 2, "{report:?}");
    assert!(!stale.exists() && !dirty.exists() && fresh.exists());
    let dirty_entry = entry(&report, &dirty);
    let snapshot = dirty_entry.snapshot_ref.expect("a snapshot ref").0;
    assert_eq!(
        git(&root, &["show", &format!("{snapshot}:draft.txt")]).trim(),
        "unsaved"
    );
}

#[tokio::test]
async fn list_worktrees_populates_last_used_at_and_cleanup_plan() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-inv", "title": "p-inv", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let stale = wt_dir.join("inv-stale");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "inv-stale",
            &stale.to_string_lossy(),
        ],
    );
    let admin = root.join(".git").join("worktrees").join("inv-stale");
    let status = Command::new("find")
        .arg(&stale)
        .arg(&admin)
        .args(["-exec", "touch", "-h", "-t", "202601010000", "{}", "+"])
        .status()
        .unwrap();
    assert!(status.success());
    let stale = stale.canonicalize().unwrap();
    let fresh = wt_dir.join("inv-fresh");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "inv-fresh",
            &fresh.to_string_lossy(),
        ],
    );
    let fresh = fresh.canonicalize().unwrap();

    let frame = |v: serde_json::Value| -> ClientFrame { serde_json::from_value(v).unwrap() };
    let inv = t
        .host
        .command(frame(
            serde_json::json!({"type":"list_worktrees","reqId":"lw-1","clientRequestId":"lw-1"}),
        ))
        .await
        .unwrap()
        .worktree_inventory
        .expect("inventory");
    let row = |p: &Path| {
        inv.worktrees
            .iter()
            .find(|r| r.path.as_str() == p.to_string_lossy())
            .cloned()
            .unwrap_or_else(|| panic!("row for {} in {:?}", p.display(), inv.worktrees))
    };
    let stale_row = row(&stale);
    assert!(stale_row.last_used_at.is_some(), "{stale_row:?}");
    let stale_cleanup = stale_row.cleanup.expect("cleanup decision");
    assert!(stale_cleanup.planned, "{stale_cleanup:?}");
    assert!(
        stale_cleanup.reason.0.contains("no thread uses it"),
        "{stale_cleanup:?}"
    );
    let fresh_row = row(&fresh);
    assert!(fresh_row.last_used_at.is_some(), "{fresh_row:?}");
    let fresh_cleanup = fresh_row.cleanup.expect("cleanup decision");
    assert!(!fresh_cleanup.planned, "{fresh_cleanup:?}");
    assert!(
        fresh_cleanup.reason.0.contains("less than an hour"),
        "{fresh_cleanup:?}"
    );
    let main_row = row(&root);
    assert!(
        main_row.cleanup.is_none(),
        "main checkout has no cleanup plan"
    );

    // Turning cleanup off clears cleanup plans from inventory rows.
    t.host
        .command(frame(serde_json::json!({
            "type": "update_settings",
            "reqId": "lw-off",
            "clientRequestId": "lw-off",
            "worktreeCleanup": { "mode": "off" }
        })))
        .await
        .unwrap();
    let inv_off = t
        .host
        .command(frame(
            serde_json::json!({"type":"list_worktrees","reqId":"lw-2","clientRequestId":"lw-2"}),
        ))
        .await
        .unwrap()
        .worktree_inventory
        .expect("inventory");
    let stale_off = inv_off
        .worktrees
        .iter()
        .find(|r| r.path.as_str() == stale.to_string_lossy())
        .unwrap();
    assert!(stale_off.cleanup.is_none(), "{stale_off:?}");
}

#[tokio::test]
async fn scheduled_storage_cleanup_respects_preview_and_keeps_dirty_without_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-sched", "title": "p-sched", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let stale = wt_dir.join("sched-stale");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "sched-stale",
            &stale.to_string_lossy(),
        ],
    );
    let admin = root.join(".git").join("worktrees").join("sched-stale");
    let status = Command::new("find")
        .arg(&stale)
        .arg(&admin)
        .args(["-exec", "touch", "-h", "-t", "202601010000", "{}", "+"])
        .status()
        .unwrap();
    assert!(status.success());
    let stale = stale.canonicalize().unwrap();

    // Open a host with a short periodic cleanup interval to verify the automatic schedule fires,
    // publishes an Automatic report, and holds at the preview gate without deleting anything.
    let _ = goat2_host::worktree::handles::TEST_RUNNER.set(quiet_lsof);
    let (store, report) = LaneAStore::open(&data).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(FakeScript::default());
    let stall = StallRecorder::open(&data).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        storage_cleanup_sweep: Some(Duration::from_millis(80)),
        ..HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into()).with_worktree_runtime(
            std::sync::Arc::new(goat2_host::worktree::WorktreeRuntimeDispatch),
        )
    };
    let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    let mut sub = host.watch_storage_cleanup();
    assert!(sub.borrow_and_update().is_none());
    host.start(&settled).await.unwrap();

    tokio::time::timeout(Duration::from_secs(10), sub.changed())
        .await
        .expect("scheduled sweep published a report")
        .unwrap();
    let auto_report = sub
        .borrow_and_update()
        .clone()
        .expect("scheduled cleanup report");
    assert_eq!(
        auto_report.trigger,
        goat2_contracts::storage_cleanup::StorageCleanupTrigger::Automatic
    );
    assert_eq!(auto_report.counts.removed, 0, "{auto_report:?}");
    let preview = auto_report
        .worktree_preview
        .as_ref()
        .expect("preview gate held automatic removal");
    assert_eq!(preview.planned_count, 1, "{auto_report:?}");
    assert!(stale.exists(), "preview gate must not delete worktree");

    // Disable snapshot coverage and make the worktree dirty: even with preview off, cleanup keeps it.
    std::fs::write(stale.join("unsaved.txt"), "keep me").unwrap();
    let frame = |v: serde_json::Value| -> ClientFrame { serde_json::from_value(v).unwrap() };
    host.command(frame(serde_json::json!({
        "type": "update_settings",
        "reqId": "sched-no-snap",
        "clientRequestId": "sched-no-snap",
        "storageCleanup": {
            "worktreeCleanupPreview": false,
            "worktreeSnapshotChanges": false
        }
    })))
    .await
    .unwrap();
    let manual = host
        .command(frame(serde_json::json!({
            "type": "run_storage_cleanup",
            "reqId": "sched-run",
            "clientRequestId": "sched-run"
        })))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("manual report");
    assert_eq!(manual.counts.removed, 0, "{manual:?}");
    assert!(
        stale.exists(),
        "dirty worktree kept when snapshotChanges=false"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn default_worktree_on_merge_does_not_plan_fresh_zero_commit_worktree_with_remote() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let bare = dir.path().join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    let root = project(dir.path()).canonicalize().unwrap();
    git(&root, &["remote", "add", "origin", &bare.to_string_lossy()]);
    git(&root, &["push", "-q", "-u", "origin", "main"]);
    git(&root, &["remote", "set-head", "origin", "main"]);

    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-rem", "title": "p-rem", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let id = start(
        &t,
        "fresh-remote-wt",
        &root,
        strategy(serde_json::json!({
            "type": "worktree",
            "branch": "fresh-zero-commit",
            "baseRef": "main",
            "startFromOrigin": true
        })),
    )
    .await;
    eventually("fresh worktree ready and run completed", 15, || {
        t.host.store().card(&id).is_some_and(|c| {
            c.workspace
                .as_ref()
                .and_then(|w| w.worktree_path.as_ref())
                .is_some()
                && c.latest_run_completed_at.is_some()
        })
    })
    .await;
    let wt_path = PathBuf::from(
        t.host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .worktree_path
            .unwrap(),
    )
    .canonicalize()
    .unwrap();
    // Stop idle/open agent session so session_alive is false and only cleanup rules protect it.
    t.host.shutdown().await;
    drop(t);

    // Reopen host cleanly with default settings (worktreeOnMerge=true, worktreeUnchanged=false).
    let t2 = open(&data).await;
    std::fs::write(wt_path.join("wip.txt"), "uncommitted work").unwrap();
    let frame = |v: serde_json::Value| -> ClientFrame { serde_json::from_value(v).unwrap() };
    let inv = t2
        .host
        .command(frame(
            serde_json::json!({"type":"list_worktrees","reqId":"lw-rem","clientRequestId":"lw-rem"}),
        ))
        .await
        .unwrap()
        .worktree_inventory
        .expect("inventory");
    let row = inv
        .worktrees
        .iter()
        .find(|r| r.path.as_str() == wt_path.to_string_lossy())
        .expect("fresh worktree row");
    let cleanup = row.cleanup.as_ref().expect("cleanup status");
    assert!(
        !cleanup.planned,
        "fresh zero-commit thread worktree must NOT be planned by worktree_on_merge: {cleanup:?}"
    );

    // Even with preview off, running cleanup under default rules must keep this active thread's worktree.
    t2.host
        .command(frame(serde_json::json!({
            "type": "update_settings",
            "reqId": "rem-no-prev",
            "clientRequestId": "rem-no-prev",
            "storageCleanup": { "worktreeCleanupPreview": false }
        })))
        .await
        .unwrap();
    let report = t2
        .host
        .command(frame(serde_json::json!({
            "type": "run_storage_cleanup",
            "reqId": "rem-run",
            "clientRequestId": "rem-run"
        })))
        .await
        .unwrap()
        .storage_cleanup_report
        .expect("report");
    assert_eq!(report.counts.removed, 0, "{report:?}");
    assert!(
        wt_path.exists(),
        "fresh zero-commit worktree must survive default cleanup"
    );
    t2.host.shutdown().await;
}

fn approve_frame(
    id: &ThreadId,
    key: &str,
    run: &goat2_contracts::RunId,
    digest: &str,
) -> ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "approve_worktree_script", "reqId": key, "clientRequestId": key,
        "threadId": id, "expectedRunId": run, "expectedDigest": digest,
    }))
    .unwrap()
}

/// The refusals with approval details in a thread's log: (run, reason, shown digest).
fn approval_refusals(
    t: &T,
    id: &ThreadId,
) -> Vec<(
    goat2_contracts::RunId,
    Option<PreparationFailureReason>,
    String,
)> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::ItemCompleted(i) => match &i.item.body {
                TurnItemBody::WorkspacePreparation {
                    reason,
                    setup_script_approval: Some(shown),
                    ..
                } => Some((i.run_id.clone(), reason.clone(), shown.digest.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn start_frame(key: &str, root: &Path) -> ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": key, "clientRequestId": key,
        "kind": "user", "cwd": root, "text": "work",
        "modelSelection": {"instanceId": "codex", "model": "test-model"},
        "workspaceStrategy": {"type": "worktree", "baseRef": "main", "startFromOrigin": false}
    }))
    .unwrap()
}

fn has_setup_approval(data: &Path, root: &Path) -> bool {
    goat2_host::worktree::setup_script::ApprovedScriptDigests::load_from_data_dir_optional(data)
        .unwrap()
        .is_some_and(|store| store.expected_project_digest(root, "Setup").is_some())
}

/// R1-L1b: the setup-script digest gate is on by default for a new worktree thread. An unapproved
/// `goat.json` script is refused with its digest; only an approval of exactly the digest the
/// refusal showed, while the script still hashes to it, records it and runs it (Approve & Run). A
/// stale run, a forged digest, or a script changed after the card was drawn approve nothing, and a
/// script changed after its approval (a `git pull`) is refused again.
#[tokio::test]
async fn approve_and_run_runs_only_the_setup_script_the_refusal_showed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let id = t
        .host
        .command(start_frame("approve-a", &root))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("setup refused by default", 60, || {
        approval_refusals(&t, &id).len() == 1
            && preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let (run, reason, shown) = approval_refusals(&t, &id).remove(0);
    assert_eq!(reason, Some(PreparationFailureReason::SetupScript));
    let worktree = PathBuf::from(workspace(&t, &id).worktree_path.unwrap());
    assert!(
        !worktree.join(".setup-done").exists(),
        "unapproved setup must not run"
    );
    assert!(turns(&t, &id).is_empty());

    // A run that is not the refusal, and a digest that is not the one shown, approve nothing.
    let stale = goat2_contracts::RunId::new("prep-stale".to_string());
    assert!(
        t.host
            .command(approve_frame(&id, "stale", &stale, &shown))
            .await
            .is_err()
    );
    assert!(
        t.host
            .command(approve_frame(&id, "forged", &run, &"0".repeat(64)))
            .await
            .is_err()
    );
    // An agent edits the script after the card was drawn and asks to approve its own version:
    // its digest was never shown, so it is refused; the shown digest no longer matches the file.
    let goat_json = worktree.join("goat.json");
    let original = std::fs::read_to_string(&goat_json).unwrap();
    std::fs::write(
        &goat_json,
        original.replace("echo prepared", "echo tampered"),
    )
    .unwrap();
    let tampered = goat2_host::worktree::setup_script::compute_script_sha256_in_worktree(
        &goat2_host::worktree::setup_script::goat_json_setup_script(&worktree).unwrap(),
        &worktree,
    )
    .unwrap();
    assert_ne!(tampered, shown);
    assert!(
        t.host
            .command(approve_frame(&id, "self", &run, &tampered))
            .await
            .is_err()
    );
    let changed = t
        .host
        .command(approve_frame(&id, "changed", &run, &shown))
        .await;
    assert!(
        changed.is_err(),
        "a script changed after it was shown must not be approved"
    );
    assert!(!has_setup_approval(&data, &root));
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Failed));
    assert!(!worktree.join(".setup-done").exists());

    // The person approves what they saw: it is recorded and the preparation runs it.
    std::fs::write(&goat_json, original).unwrap();
    t.host
        .command(approve_frame(&id, "approve", &run, &shown))
        .await
        .unwrap();
    assert!(has_setup_approval(&data, &root));
    eventually("approved setup runs and the turn starts", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Ready));
    assert_eq!(
        std::fs::read_to_string(worktree.join(".setup-done"))
            .unwrap()
            .trim(),
        "prepared"
    );

    // The script changes upstream after its approval: the next worktree refuses it again.
    let committed = std::fs::read_to_string(root.join("goat.json")).unwrap();
    std::fs::write(
        root.join("goat.json"),
        committed.replace("echo prepared", "echo pulled"),
    )
    .unwrap();
    git(&root, &["commit", "-qam", "pull a changed setup script"]);
    let next = t
        .host
        .command(start_frame("approve-b", &root))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("changed setup refused again", 60, || {
        approval_refusals(&t, &next).len() == 1
            && preparation(&t, &next) == Some(WorktreePreparation::Failed)
    })
    .await;
    let (_, reason, digest) = approval_refusals(&t, &next).remove(0);
    assert_eq!(reason, Some(PreparationFailureReason::SetupScript));
    assert_ne!(digest, shown);
    let next_tree = PathBuf::from(workspace(&t, &next).worktree_path.unwrap());
    assert!(!next_tree.join(".setup-done").exists());
    assert!(turns(&t, &next).is_empty());
    t.host.shutdown().await;
}

/// R1-L1b: an executable `post-checkout` hook is refused before `git worktree add` runs it,
/// until the person approves the digest the refusal showed; a hook changed afterwards is refused
/// again.
#[cfg(unix)]
#[tokio::test]
async fn approve_and_run_approves_only_the_shown_post_checkout_hook() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = dir.path().join("hooked");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "hello\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    let marker = dir.path().join("hook-ran");
    let hook = root.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        format!("#!/bin/sh\necho ran >> '{}'\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let t = open(&data).await;
    let id = t
        .host
        .command(start_frame("hook-a", &root))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("hook refused by default", 60, || {
        approval_refusals(&t, &id).len() == 1
            && preparation(&t, &id) == Some(WorktreePreparation::Failed)
    })
    .await;
    let (run, reason, shown) = approval_refusals(&t, &id).remove(0);
    assert_eq!(reason, Some(PreparationFailureReason::WorktreeHook));
    assert_eq!(
        shown,
        goat2_host::worktree::setup_script::compute_file_sha256(&hook).unwrap()
    );
    assert!(!marker.exists(), "an unapproved hook must not run");
    assert!(
        t.host
            .command(approve_frame(&id, "forged", &run, &"1".repeat(64)))
            .await
            .is_err()
    );
    t.host
        .command(approve_frame(&id, "approve", &run, &shown))
        .await
        .unwrap();
    eventually("approved hook runs and the turn starts", 60, || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(preparation(&t, &id), Some(WorktreePreparation::Ready));
    assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().count(), 1);

    // The hook changes after its approval: the next worktree refuses it before git runs it.
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho ran >> '{}'\necho changed\n",
            marker.display()
        ),
    )
    .unwrap();
    let next = t
        .host
        .command(start_frame("hook-b", &root))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("changed hook refused again", 60, || {
        approval_refusals(&t, &next).len() == 1
            && preparation(&t, &next) == Some(WorktreePreparation::Failed)
    })
    .await;
    let (_, reason, digest) = approval_refusals(&t, &next).remove(0);
    assert_eq!(reason, Some(PreparationFailureReason::WorktreeHook));
    assert_ne!(digest, shown);
    assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().count(), 1);
    t.host.shutdown().await;
}

// P5-09 clean_worktree_build_artifacts through the host: list_worktrees reports the build output
// and its .dSYM count, the main checkout is refused (passing), the worktree's ignored target/ goes
// while tracked files stay, and the same key replays the first answer.
#[tokio::test]
async fn clean_worktree_build_artifacts_removes_ignored_build_output() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path()).canonicalize().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-ba", "title": "p-ba", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let t = open(&data).await;
    let wt_dir = data.join("worktrees").join("project");
    std::fs::create_dir_all(&wt_dir).unwrap();
    let wt = wt_dir.join("ba");
    git(
        &root,
        &["worktree", "add", "-q", "-b", "ba", &wt.to_string_lossy()],
    );
    let wt = wt.canonicalize().unwrap();
    std::fs::write(root.join(".git/info/exclude"), "target/\n").unwrap();
    for name in ["a", "b"] {
        std::fs::create_dir_all(wt.join(format!("target/debug/deps/{name}.dSYM"))).unwrap();
    }
    std::fs::write(wt.join("target/debug/out.bin"), vec![0u8; 8192]).unwrap();

    let list = t
        .host
        .command(ClientFrame::ListWorktrees {
            req_id: "l".into(),
            client_request_id: "ba-list".into(),
            repo: None,
        })
        .await
        .unwrap()
        .worktree_inventory
        .unwrap();
    let row = list
        .worktrees
        .iter()
        .find(|r| r.path.as_str() == wt.to_string_lossy())
        .unwrap();
    let artifacts = row.build_artifacts.as_ref().expect("build output reported");
    assert_eq!(
        artifacts
            .folders
            .iter()
            .map(|f| f.0.as_str())
            .collect::<Vec<_>>(),
        ["target"]
    );
    assert_eq!(artifacts.dsym_count, 2);
    let main = list.worktrees.iter().find(|r| r.main).unwrap();
    assert!(
        main.build_artifacts.is_none(),
        "the main checkout reports none"
    );

    let clean = |key: &str, path: &Path| ClientFrame::CleanWorktreeBuildArtifacts {
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        path: goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap(),
    };
    let e = t.host.command(clean("ba-main", &root)).await.unwrap_err();
    assert_eq!(e.reason, "main_checkout", "{e:?}");
    let e = t
        .host
        .command(clean("ba-none", &dir.path().join("elsewhere")))
        .await
        .unwrap_err();
    assert_eq!(e.reason, "not_a_worktree", "{e:?}");

    let done = t
        .host
        .command(clean("ba-wt", &wt))
        .await
        .unwrap()
        .worktree_build_artifacts_cleanup
        .expect("a cleanup answer");
    assert_eq!(
        done.removed
            .iter()
            .map(|f| f.0.as_str())
            .collect::<Vec<_>>(),
        ["target"]
    );
    assert!(
        done.bytes_freed.as_ref().is_some_and(|b| b.0 >= 8192),
        "{done:?}"
    );
    assert!(!wt.join("target").exists());
    assert!(wt.join("README.md").exists() && wt.join("goat.json").exists());
    // A repeat with the same key replays the first answer and removes nothing new.
    std::fs::create_dir_all(wt.join("target/rebuilt")).unwrap();
    let replay = t.host.command(clean("ba-wt", &wt)).await.unwrap();
    assert_eq!(
        replay.worktree_build_artifacts_cleanup.as_deref(),
        Some(&*done)
    );
    assert!(
        wt.join("target/rebuilt").exists(),
        "a replay does not remove again"
    );
    t.host.shutdown().await;
}

/// 2026-12-29: four reads that never returned made every ordinary check of their disk fail, so a thread whose own
/// worktree was fine could not get a message until the host restarted.
#[cfg(unix)]
#[tokio::test]
async fn a_message_reaches_a_worktree_on_a_disk_where_older_reads_still_hang() {
    use goat2_engine_api::external_volume::test_hooks::{Access, mount};
    use goat2_engine_api::fs_gate::{probe, test_hooks::stick};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = project(dir.path());
    let t = open(&data).await;
    let new = strategy(serde_json::json!({
        "type": "worktree", "baseRef": "main", "startFromOrigin": false
    }));
    let id = start(&t, "disk-back", &root, new).await;
    eventually("the first turn", 60, || turns(&t, &id).len() == 1).await;
    let worktree = PathBuf::from(workspace(&t, &id).worktree_path.unwrap());

    let disk = data.join("worktrees");
    let _mounted = mount(&disk, Access::Allowed);
    let mut hung = Vec::new();
    let mut reads = tokio::task::JoinSet::new();
    for n in 0..4 {
        let folder = disk.join(format!("hung-{n}"));
        std::fs::create_dir_all(&folder).unwrap();
        hung.push(stick(&folder));
        reads.spawn(async move { probe(&folder, || ()).await });
    }
    while let Some(read) = reads.join_next().await {
        assert!(read.unwrap().is_err());
    }
    let ordinary = probe(&worktree, || ()).await;
    assert!(ordinary.is_err(), "the disk counts as not responding");

    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-again".into(),
            client_request_id: "again".into(),
            thread_id: id.clone(),
            text: "more".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("the second turn", 60, || turns(&t, &id).len() == 2).await;
    assert!(
        probe(&worktree, || ()).await.is_ok(),
        "open for every caller"
    );
    assert!(hung.iter().all(|folder| folder.parked() == 1));
    drop(hung);
    t.host.shutdown().await;
}
