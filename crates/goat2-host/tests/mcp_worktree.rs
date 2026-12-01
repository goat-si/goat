use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, ProjectId, ProjectText, RunId, ThreadChanged,
    ThreadCreated, ThreadId, ThreadKind, ThreadWorkspace,
};
use goat2_host::{
    api::{
        Caller, McpHost, SurfaceResult, WorktreeCleanupArgs, WorktreeInventoryArgs,
        WorktreeRemoveArgs, WsHost,
    },
    core::{Host, HostOptions},
    engine::fake::{FakeCall, FakeEngine, FakeScript},
    projects::{ProjectCreate, Projects, ProjectsOptions},
    stall::StallRecorder,
    store::{LaneAStore, ThreadStore},
};
use serde_json::{Value, json};
use std::{path::Path, process::Command, sync::Arc};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn value(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}

#[tokio::test]
async fn inventory_and_preview_read_managed_worktrees_without_removing_them() {
    let tmp = tempfile::tempdir().unwrap();
    // Canonical, so the paths the host reports compare equal on macOS too, where the temp
    // folder /var/folders/... is reported as /private/var/folders/....
    let base = tmp.path().canonicalize().unwrap();
    let data = base.join("data");
    let root = base.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "user.name", "Test"]);
    std::fs::write(root.join("file"), "initial").unwrap();
    git(&root, &["add", "file"]);
    git(&root, &["commit", "-qm", "initial"]);
    let managed = data.join("worktrees").join("project");
    std::fs::create_dir_all(&managed).unwrap();
    let clean = managed.join("clean");
    let dirty = managed.join("dirty");
    // A real checkout path may end in a space; MCP must return it unchanged (review P2).
    let spaced = managed.join("spaced ");
    let busy = managed.join("busy");
    let default = managed.join("default");
    git(
        &root,
        &["worktree", "add", "-qb", "busy", busy.to_str().unwrap()],
    );
    git(
        &root,
        &["worktree", "add", "-qb", "clean", clean.to_str().unwrap()],
    );
    git(
        &root,
        &["worktree", "add", "-qb", "dirty", dirty.to_str().unwrap()],
    );
    git(
        &root,
        &["worktree", "add", "-qb", "spaced", spaced.to_str().unwrap()],
    );
    git(&root, &["checkout", "-qb", "keeper"]);
    git(
        &root,
        &["worktree", "add", "-q", default.to_str().unwrap(), "main"],
    );
    std::fs::write(spaced.join("unique"), "unsaved commit").unwrap();
    git(&spaced, &["add", "unique"]);
    git(&spaced, &["commit", "-qm", "unique"]);
    std::fs::write(dirty.join("draft"), "draft").unwrap();
    let projects = Projects::open(ProjectsOptions::for_data_dir(&data)).unwrap();
    projects
        .create(ProjectCreate {
            project_id: ProjectId::new("project"),
            title: ProjectText::parse("project").unwrap(),
            workspace_root: root.display().to_string(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        })
        .unwrap();
    drop(projects);
    let (store, _) = LaneAStore::open(&data).unwrap();
    let id = ThreadId::from("finished");
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex", "modelSelection":{"instanceId":"codex","model":"test"}, "runtimeMode":"full-access", "cwd":"/"})).unwrap();
    store
        .create(
            &id,
            ThreadCreated {
                kind: ThreadKind::Worker,
                title: "finished".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
    let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":clean, "branch":"clean", "baseRef":null, "managed":true, "preparation":null})).unwrap();
    store
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(workspace)),
                ..Default::default()
            }))],
        )
        .unwrap();
    let kept_id = ThreadId::from("finished-kept");
    store
        .create(
            &kept_id,
            ThreadCreated {
                kind: ThreadKind::Worker,
                title: "finished kept".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
    let kept_workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":dirty, "branch":"dirty", "baseRef":null, "managed":true, "preparation":null})).unwrap();
    store
        .append(
            &kept_id,
            vec![
                LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    workspace: Some(Some(kept_workspace)),
                    ..Default::default()
                })),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: RunId::new("kept-run"),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: RunId::new("kept-run"),
                    outcome: goat2_contracts::RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                }),
            ],
        )
        .unwrap();
    store
        .append(
            &id,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: RunId::new("finished-run"),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: RunId::new("finished-run"),
                    outcome: goat2_contracts::RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                }),
            ],
        )
        .unwrap();
    let caller_id = ThreadId::from("live-caller");
    store
        .create(
            &caller_id,
            ThreadCreated {
                kind: ThreadKind::Bot,
                title: "caller".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
    let caller_workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":busy, "branch":"busy", "baseRef":null, "managed":true, "preparation":null})).unwrap();
    store
        .append(
            &caller_id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(caller_workspace)),
                ..Default::default()
            }))],
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), root.display().to_string()),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::from("caller"),
        run_id: RunId::from("run"),
        kind: ThreadKind::Worker,
    };
    let inventory = value(
        host.worktree_inventory(
            &caller,
            WorktreeInventoryArgs {
                repo: Some(root.display().to_string()),
            },
        )
        .await,
    );
    let entries = inventory["worktrees"].as_array().unwrap();
    serde_json::from_value::<goat2_contracts::WorktreeMcpInventoryResult>(inventory.clone())
        .expect("inventory has the contract's shape");
    assert!(
        entries
            .iter()
            .any(|e| e["path"] == spaced.to_str().unwrap()),
        "a path ending in a space is returned unchanged: {inventory}"
    );
    let clean_entry = entries
        .iter()
        .find(|e| e["path"] == clean.to_str().unwrap())
        .unwrap();
    assert_eq!(clean_entry["managed"], true);
    assert_eq!(clean_entry["threads"][0]["threadId"], "finished");
    let preview = value(
        host.worktree_cleanup(
            &caller,
            WorktreeCleanupArgs {
                repo: Some(root.display().to_string()),
                dry_run: true,
                client_request_id: "sweep".into(),
            },
        )
        .await,
    );
    assert_eq!(preview["remaining"], 0);
    serde_json::from_value::<goat2_contracts::WorktreeMcpCleanupResult>(preview.clone())
        .expect("preview has the contract's shape");
    assert!(
        preview["removed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == clean.to_str().unwrap())
    );
    assert!(
        preview["kept"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == dirty.to_str().unwrap()
                && e["reason"].as_str().unwrap().contains("uncommitted"))
    );
    assert!(clean.exists() && dirty.exists());
    host.start(&[]).await.unwrap();
    host.command(serde_json::from_value(json!({"type":"send_input", "reqId":"r", "clientRequestId":"live", "threadId":caller_id, "text":"go", "mode":"followup"})).unwrap()).await.unwrap();
    let live = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let token = fake.calls().into_iter().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == caller_id => Some(mcp_token),
                _ => None,
            });
            if let Some(grant) = token.as_deref().and_then(|t| host.grant(t))
                && let Ok(caller) = host.caller(&grant).await
            {
                break caller;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let input = |path: &Path, force| WorktreeRemoveArgs {
        path: Some(path.display().to_string()),
        thread_id: None,
        force: Some(force),
        delete_branch: None,
        delete_unsaved_branch: None,
        client_request_id: "remove".into(),
    };
    let reason = |r: SurfaceResult| serde_json::to_value(r).unwrap()["error"]["reason"].clone();
    let ended = Caller {
        run_id: RunId::from("ended"),
        ..live.clone()
    };
    assert_eq!(
        reason(host.worktree_remove(&ended, input(&clean, false)).await),
        "no_active_run"
    );
    assert!(clean.exists());
    assert_eq!(
        reason(host.worktree_remove(&live, input(&root, false)).await),
        "main_checkout"
    );
    assert_eq!(
        reason(host.worktree_remove(&live, input(&busy, false)).await),
        "busy"
    );
    assert_eq!(
        reason(host.worktree_remove(&live, input(&dirty, false)).await),
        "unsaved_work"
    );
    assert!(dirty.join("draft").exists());
    let delete = |path: &Path| WorktreeRemoveArgs {
        delete_branch: Some(true),
        force: Some(true),
        ..input(path, true)
    };
    assert_eq!(
        reason(host.worktree_remove(&live, delete(&default)).await),
        "default_branch"
    );
    assert_eq!(
        reason(host.worktree_remove(&live, delete(&spaced)).await),
        "unsaved_work"
    );
    assert!(default.exists() && spaced.exists());
    #[cfg(unix)]
    {
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&managed, &alias).unwrap();
        assert_eq!(
            reason(
                host.worktree_remove(&live, input(&alias.join("clean"), false))
                    .await
            ),
            "invalid_request"
        );
        assert!(clean.exists());
    }
    let removed = value(
        host.worktree_remove(
            &live,
            WorktreeRemoveArgs {
                path: None,
                thread_id: Some("finished".into()),
                delete_branch: Some(true),
                ..input(&clean, false)
            },
        )
        .await,
    );
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["branchDeleted"], true);
    assert!(removed["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("Thread finished still points at this path; the removed worktree's branch was deleted")));
    assert!(
        !Command::new("git")
            .current_dir(&root)
            .args(["show-ref", "--verify", "--quiet", "refs/heads/clean"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(removed["path"], clean.to_str().unwrap());
    assert!(!clean.exists());
    let inventory = value(
        host.worktree_inventory(
            &live,
            WorktreeInventoryArgs {
                repo: Some(root.display().to_string()),
            },
        )
        .await,
    );
    assert!(
        !inventory["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == clean.to_str().unwrap())
    );
    let kept = value(host.worktree_remove(&live, input(&dirty, true)).await);
    assert_eq!(kept["removed"], true);
    assert!(kept["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("Thread finished-kept still points at this path; the removed worktree's branch was kept")));
    assert!(!dirty.exists());
    host.shutdown().await;
}
