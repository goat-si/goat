//! Remote host MCP parity Slice 2 (devlog 2026-12-09-symmetric-remote-host-mcp-parity-slice2.md):
//! a full peer reads a thread's files, diff and worktree here and manages this machine's
//! schedules under its caller's runtime mode; a worker member reaches only its own launches and no
//! schedules; the calling machine refuses what the owner would before sending, and sends nothing
//! to an older peer.

use std::sync::Arc;

use goat2_contracts::ThreadKind;

use super::symmetry_tests::{
    Bound, FULL, Loop, ORIGIN_THREAD, WORKER, access, active, caller, open_host, peer, reason,
};
use super::*;
use crate::api::SurfaceResult;
use crate::core::Host;
use crate::mcp::remote_dispatch::handle_remote_surface;
use goat2_contracts::RuntimeMode;
use goat2_contracts::ThreadId;
use serde_json::Value;
use serde_json::json;
use std::path::Path;

fn thread_in(host: &Host, id: &str, mode: RuntimeMode, cwd: &Path) -> ThreadId {
    let card = crate::core::commands::create_thread(
        host,
        Some(ThreadId::new(id.to_owned())),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: id.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                mode,
                cwd.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    card.id
}

fn git(dir: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository with one committed file changed in the working tree.
fn repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    git(repo.path(), &["config", "user.email", "t@example.com"]);
    git(repo.path(), &["config", "user.name", "t"]);
    std::fs::write(repo.path().join("a.txt"), "one\n").unwrap();
    git(repo.path(), &["add", "a.txt"]);
    git(repo.path(), &["commit", "-q", "-m", "one"]);
    std::fs::write(repo.path().join("a.txt"), "two\n").unwrap();
    repo
}

async fn surface(
    host: &Host,
    node: &str,
    mode: Option<RuntimeMode>,
    path: &str,
    args: Value,
) -> SurfaceResult {
    handle_remote_surface(
        host,
        &peer(node),
        caller(),
        mode,
        path.into(),
        args,
        Some(&access()),
    )
    .await
}

fn value(result: &SurfaceResult) -> &Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_full_peer_reads_a_threads_files_diff_and_worktree_a_worker_does_not() {
    let (dir, repo) = (tempfile::tempdir().unwrap(), repo());
    let host = open_host(dir.path(), "m-here").await;
    host.set_peer_dialer(Arc::new(Bound));
    let t = thread_in(&host, "thr_files", RuntimeMode::FullAccess, repo.path());

    let read = surface(
        &host,
        FULL,
        None,
        "workspace.read",
        json!({"threadId": t, "path": "a.txt"}),
    )
    .await;
    assert_eq!(value(&read)["contents"], "two\n");
    let listed = surface(&host, FULL, None, "workspace.list", json!({"threadId": t})).await;
    assert!(value(&listed).to_string().contains("a.txt"), "{listed:?}");
    let diff = surface(&host, FULL, None, "thread.diff", json!({"threadId": t})).await;
    assert!(value(&diff).to_string().contains("a.txt"), "{diff:?}");
    let status = surface(&host, FULL, None, "worktree.status", json!({"threadId": t})).await;
    assert_eq!(reason(&status), "ok", "{status:?}");

    // A worker member reads only the threads it launched here.
    for (path, args) in [
        ("workspace.read", json!({"threadId": t, "path": "a.txt"})),
        ("thread.diff", json!({"threadId": t})),
        ("worktree.status", json!({"threadId": t})),
        ("pull_request.list", json!({"threadId": t})),
    ] {
        assert_eq!(
            reason(&surface(&host, WORKER, None, path, args).await),
            "not_authorized",
            "{path}"
        );
    }
    // The thread is named; a read never arrives as a write; no third machine; no terminals.
    for (mode, path, args) in [
        (None, "thread.diff", json!({})),
        (
            Some(RuntimeMode::FullAccess),
            "thread.diff",
            json!({"threadId": t}),
        ),
        (
            None,
            "workspace.read",
            json!({"threadId": t, "path": "a.txt", "host": "m-c"}),
        ),
        (None, "terminal.list", json!({})),
    ] {
        assert_eq!(
            reason(&surface(&host, FULL, mode, path, args).await),
            "invalid_params",
            "{path}"
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn a_full_peer_manages_schedules_under_its_mode_a_worker_does_not() {
    let (dir, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let host = open_host(dir.path(), "m-here").await;
    host.set_peer_dialer(Arc::new(Bound));
    host.forge_state()
        .projects()
        .as_ref()
        .unwrap()
        .create(crate::projects::ProjectCreate {
            project_id: goat2_contracts::ProjectId::new("proj"),
            title: goat2_contracts::ProjectText::parse("proj").unwrap(),
            workspace_root: root.path().display().to_string(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        })
        .unwrap();
    let create = json!({"projectId": "proj", "prompt": "Check CI", "schedule": {"type": "interval", "everyMs": 3_600_000}});
    let edits = RuntimeMode::AutoAcceptEdits;

    // Schedules are machine state: a worker member neither reads nor writes them.
    let refused = surface(
        &host,
        WORKER,
        Some(RuntimeMode::FullAccess),
        "schedule.create",
        create.clone(),
    )
    .await;
    assert_eq!(reason(&refused), "not_authorized");
    assert_eq!(
        reason(&surface(&host, WORKER, None, "schedule.list", json!({})).await),
        "not_authorized"
    );
    let unknown = json!({"projectId": "nope", "prompt": "x", "schedule": {"type": "interval", "everyMs": 3_600_000}});
    assert_eq!(
        reason(&surface(&host, FULL, Some(edits.clone()), "schedule.create", unknown).await),
        "project_not_found"
    );

    // Created in the project's folder, each run a fresh thread at the caller's mode.
    let created = surface(&host, FULL, Some(edits.clone()), "schedule.create", create).await;
    let id = value(&created)["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    let task = host
        .bot_state()
        .scheduled_tasks()
        .get_task(&id)
        .unwrap()
        .unwrap();
    assert_eq!(task.creator_runtime_mode, Some(edits.clone()));
    assert_eq!(task.bound_thread_id, None);
    // No folder is stored: each run looks the project's up.
    assert_eq!(task.creator_cwd, None);
    let listed = surface(&host, FULL, None, "schedule.list", json!({})).await;
    assert_eq!(value(&listed)["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(
        reason(&surface(&host, FULL, None, "scheduler.status", json!({})).await),
        "ok"
    );

    // A caller below the task's mode cannot change what it runs; at that mode it can.
    let lower = Some(RuntimeMode::ApprovalRequired);
    let prompt = json!({"scheduledTaskId": id, "prompt": "Check CI twice"});
    assert_eq!(
        reason(
            &surface(
                &host,
                FULL,
                lower.clone(),
                "schedule.update",
                prompt.clone()
            )
            .await
        ),
        "not_allowed"
    );
    assert_eq!(
        reason(&surface(&host, FULL, Some(edits.clone()), "schedule.update", prompt).await),
        "ok"
    );
    let bind = json!({"scheduledTaskId": id, "bindToCurrentThread": true});
    assert_eq!(
        reason(&surface(&host, FULL, Some(edits.clone()), "schedule.update", bind).await),
        "invalid_params"
    );

    // Running it now takes full access, as here, whatever mode the task was made with.
    let run = json!({"taskId": id, "clientRequestId": "run-1"});
    assert_eq!(
        reason(
            &surface(
                &host,
                WORKER,
                Some(RuntimeMode::FullAccess),
                "schedule.run",
                run.clone()
            )
            .await
        ),
        "not_authorized"
    );
    assert_eq!(
        reason(
            &surface(
                &host,
                FULL,
                Some(edits.clone()),
                "schedule.run",
                run.clone()
            )
            .await
        ),
        "not_allowed"
    );
    let ran = surface(
        &host,
        FULL,
        Some(RuntimeMode::FullAccess),
        "schedule.run",
        run,
    )
    .await;
    assert!(
        format!("{ran:?}").contains("scheduled-task runner"),
        "this host has no scheduler runner, so an admitted run says that: {ran:?}"
    );

    let delete = json!({"scheduledTaskId": id});
    assert_eq!(
        reason(
            &surface(
                &host,
                WORKER,
                Some(edits.clone()),
                "schedule.delete",
                delete.clone()
            )
            .await
        ),
        "not_authorized"
    );
    assert_eq!(
        reason(&surface(&host, FULL, lower, "schedule.delete", delete).await),
        "ok"
    );
    assert!(
        host.bot_state()
            .scheduled_tasks()
            .get_task(&id)
            .unwrap()
            .is_none()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn host_reaches_another_machines_files_and_schedules_and_an_older_one_gets_nothing() {
    let (dir_a, dir_b, repo) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        repo(),
    );
    let caller_host = open_host(dir_a.path(), FULL).await;
    let owner = open_host(dir_b.path(), "m-here").await;
    owner.set_peer_dialer(Arc::new(Bound));
    let target = thread_in(
        &owner,
        "thr_target",
        RuntimeMode::AutoAcceptEdits,
        repo.path(),
    );
    let me = thread_in(
        &caller_host,
        ORIGIN_THREAD,
        RuntimeMode::FullAccess,
        dir_a.path(),
    );
    let me = active(&caller_host, &me);
    let all: Vec<String> = goat2_host_peer::peer::MESH_CAPABILITIES
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: all.clone(),
        seen: seen.clone(),
    }));
    let call = |path: &'static str, args: Value| {
        let (host, me) = (caller_host.clone(), me.clone());
        async move { surface_with_host(&host, &me, path, &args).await }
    };

    let read = call(
        "workspace.read",
        json!({"threadId": target, "path": "a.txt", "host": "m-here"}),
    )
    .await
    .unwrap();
    assert_eq!(value(&read)["contents"], "two\n");
    assert_eq!(value(&read)["host"], "m-here");
    let diff = call("thread.diff", json!({"threadId": target, "host": "m-here"}))
        .await
        .unwrap();
    assert!(value(&diff).to_string().contains("a.txt"), "{diff:?}");
    let listed = call("schedule.list", json!({"host": "m-here"}))
        .await
        .unwrap();
    assert_eq!(value(&listed)["tasks"], json!([]));
    let frames = seen.lock().unwrap().clone();
    assert!(
        frames
            .iter()
            .all(|f| f["body"]["op"] == "surface_read" && f["body"]["args"].get("host").is_none()),
        "{frames:?}"
    );

    // No machine named, or this machine: the call runs here.
    assert!(
        call("thread.diff", json!({"threadId": target}))
            .await
            .is_none()
    );
    assert!(
        call("thread.diff", json!({"threadId": target, "host": FULL}))
            .await
            .is_none()
    );
    // Refused here, before anything is sent: no thread named; a forge search; a write to bind here.
    let before = seen.lock().unwrap().len();
    for (path, args) in [
        ("thread.diff", json!({"host": "m-here"})),
        (
            "pull_request.list",
            json!({"machine": "m-here", "scope": "search"}),
        ),
        (
            "schedule.update",
            json!({"host": "m-here", "scheduledTaskId": "s", "bindToCurrentThread": true}),
        ),
        // A webhook signature's secret never leaves this machine (C-Gate r1 P1).
        (
            "schedule.create",
            json!({"host": "m-here", "projectId": "proj", "prompt": "x", "schedule": {"type": "interval", "everyMs": 3_600_000, "signature": {"header": "X-Sig", "secret": "s3cret"}}}),
        ),
    ] {
        assert_eq!(
            reason(&call(path, args).await.unwrap()),
            "invalid_params",
            "{path}"
        );
    }
    assert_eq!(seen.lock().unwrap().len(), before, "nothing was sent");
    assert!(!format!("{:?}", seen.lock().unwrap()).contains("s3cret"));

    // An owning machine that serves the other schedule writes but not schedule.run: nothing sent.
    let no_run: Vec<String> = (all.iter())
        .filter(|c| *c != goat2_host_peer::peer::MESH_CAP_REMOTE_SCHEDULE_RUN)
        .cloned()
        .collect();
    let seen_run = Arc::new(std::sync::Mutex::new(Vec::new()));
    let older_owner = |caps: Vec<String>, seen: Arc<std::sync::Mutex<Vec<Value>>>| {
        caller_host.set_peer_dialer(Arc::new(Loop {
            receiver: owner.clone(),
            access: access(),
            caps,
            seen,
        }));
    };
    older_owner(all.clone(), seen_run.clone());
    let run = json!({"host": "m-here", "taskId": "missing", "clientRequestId": "run-1"});
    let sent = call("schedule.run", run.clone()).await.unwrap();
    assert_ne!(reason(&sent), "remote_outdated");
    let frame = seen_run.lock().unwrap().pop().expect("the run was sent");
    assert_eq!(frame["body"]["op"], "surface_write", "{frame}");
    assert_eq!(frame["body"]["path"], "schedule.run", "{frame}");
    assert_eq!(frame["body"]["callerRuntimeMode"], "full-access", "{frame}");
    assert!(frame["body"]["args"].get("host").is_none(), "{frame}");
    seen_run.lock().unwrap().clear();
    older_owner(no_run, seen_run.clone());
    let outdated = call("schedule.run", run).await.unwrap();
    assert_eq!(reason(&outdated), "remote_outdated");
    assert!(seen_run.lock().unwrap().is_empty());

    // An owning machine without the capability: remote_outdated, nothing sent.
    let older: Vec<String> = all
        .into_iter()
        .filter(|c| c != goat2_host_peer::peer::MESH_CAP_REMOTE_WORKSPACES)
        .collect();
    let seen_old = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: older,
        seen: seen_old.clone(),
    }));
    let outdated = call(
        "workspace.read",
        json!({"threadId": target, "path": "a.txt", "host": "m-here"}),
    )
    .await
    .unwrap();
    assert_eq!(reason(&outdated), "remote_outdated");
    assert!(seen_old.lock().unwrap().is_empty());
    caller_host.shutdown().await;
    owner.shutdown().await;
}

/// C-Gate r1 P2: a person asked to approve a schedule write that names another machine sees it.
#[tokio::test]
async fn the_schedule_approval_card_names_the_machine_a_write_goes_to() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), "m-here").await;
    let me = thread_in(&host, "thr_ask", RuntimeMode::ApprovalRequired, dir.path());
    let me = active(&host, &me);
    let gate = crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
        &host,
        &me,
        "schedule.create",
        None,
        true,
        false,
    );
    let gated =
        goat2_host_ports::remote_symmetry::with_schedule_machine(Some("m-b".into()), gate).await;
    assert!(matches!(gated, Err(SurfaceResult::NeedsHuman { .. })));
    let summaries: Vec<String> = host
        .store()
        .read_after(&me.thread_id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            goat2_contracts::LogEvent::RequestOpened(opened) => Some(opened.summary),
            _ => None,
        })
        .collect();
    assert_eq!(
        summaries,
        ["Allow this agent to manage scheduled tasks on m-b?"]
    );
    host.shutdown().await;
}
