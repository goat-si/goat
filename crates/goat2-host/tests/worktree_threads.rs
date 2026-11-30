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
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("the parent runs", 30, || !turns(&t, &parent).is_empty()).await;
    let child = t
        .host
        .command(ClientFrame::StartThread {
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
        thread_id: parent.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    let stopped = t
        .host
        .thread_stop(
            &caller,
            goat2_host::api::ThreadStopArgs {
                thread_id: child.clone(),
            },
        )
        .await;
    assert!(
        serde_json::to_value(&stopped).unwrap()["status"] == "ok",
        "{:?}",
        serde_json::to_value(&stopped)
    );
    std::fs::write(&gate, "").unwrap();
    eventually("the preparation finishes", 60, || {
        preparation(&t, &child) == Some(WorktreePreparation::Ready)
    })
    .await;
    // The finished preparation does not start the stopped child; resuming its queue does.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        turns(&t, &child).is_empty(),
        "the stopped child did not start"
    );
    t.host
        .command(ClientFrame::ResumeQueue {
            req_id: "r-resume".into(),
            client_request_id: "resume".into(),
            thread_id: child.clone(),
        })
        .await
        .unwrap();
    eventually("the child runs after resume", 30, || {
        !turns(&t, &child).is_empty()
    })
    .await;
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
    // A start whose launch cannot be saved is refused instead of losing its options.
    std::fs::remove_dir_all(&launch_dir).unwrap();
    std::fs::write(&launch_dir, "a file where the folder goes").unwrap();
    let refused = t
        .host
        .command(ClientFrame::StartThread {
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
        })
        .await;
    assert!(refused.is_err(), "{refused:?}");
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
async fn mcp_thread_start_in_a_project_starts_in_its_folder_and_refuses_unknown_or_archived() {
    use goat2_host::api::{McpHost, ThreadStartArgs};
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
    let t = open_with(&data, manual()).await;
    // The caller runs somewhere else: the project's folder wins over the caller's.
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (_parent, me) = mcp_parent(&t, &elsewhere, None).await;
    let pid = |s: &str| serde_json::from_value(serde_json::json!(s)).unwrap();
    let child = started_id(
        &t.host
            .thread_start(
                &me,
                ThreadStartArgs {
                    task: "project work".into(),
                    client_request_id: Some("in-project".into()),
                    project_id: Some(pid("p-live")),
                    ..Default::default()
                },
            )
            .await,
    );
    let card = t.host.store().card(&child).unwrap();
    assert_eq!(card.project_id, Some(pid("p-live")));
    assert_eq!(PathBuf::from(&card.engine.cwd), root);
    for (id, reason) in [
        ("p-none", "project_not_found"),
        ("p-old", "project_archived"),
    ] {
        let refused = serde_json::to_value(
            t.host
                .thread_start(
                    &me,
                    ThreadStartArgs {
                        task: "nope".into(),
                        client_request_id: Some(format!("k-{id}")),
                        project_id: Some(pid(id)),
                        ..Default::default()
                    },
                )
                .await,
        )
        .unwrap();
        assert_eq!(refused["error"]["reason"], reason, "{refused}");
    }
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
