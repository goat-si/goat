use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, ProjectId, ProjectText, RunId, ThreadChanged,
    ThreadCreated, ThreadId, ThreadKind, ThreadWorkspace,
};
use goat2_host::{
    api::{Caller, McpHost, SurfaceResult, WorktreeCleanupArgs, WorktreeInventoryArgs},
    core::{Host, HostOptions},
    engine::fake::{FakeEngine, FakeScript},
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
                engine,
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
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), root.display().to_string()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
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
}
