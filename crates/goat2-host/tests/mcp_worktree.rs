use goat2_contracts::{
    EngineConfig, FollowUpMode, ItemId, LogEvent, ParentRef, ProjectId, ProjectText, RunId,
    ThreadChanged, ThreadCreated, ThreadId, ThreadKind, ThreadWorkspace,
};
use goat2_host::{
    api::{
        Caller, McpHost, SurfaceResult, WorktreeCleanupArgs, WorktreeInventoryArgs,
        WorktreeListArgs, WorktreeRemoveArgs, WsHost,
    },
    core::{Host, HostOptions},
    engine::fake::{FakeCall, FakeEngine, FakeScript},
    projects::{ProjectCreate, Projects, ProjectsOptions},
    stall::StallRecorder,
    store::{LaneAStore, ThreadStore},
};
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

fn git(dir: &Path, args: &[&str]) {
    let output = goat2_host_testkit::git()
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

fn repo(dir: &Path, branches: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.invalid"]);
    git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("file"), "initial").unwrap();
    git(dir, &["add", "file"]);
    git(dir, &["commit", "-qm", "initial"]);
    for branch in branches {
        git(dir, &["branch", branch]);
    }
}

/// worktree.list reads only the caller's own thread or one of its children (review P1 on
/// da5dfca1): another thread, here in another project, is refused before its card's project or
/// worktree is read and before git runs, so none of that project's refs or paths come back.
#[tokio::test]
async fn worktree_list_reads_only_own_thread_and_own_children() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let data = base.join("data");
    let mine = base.join("mine");
    let theirs = base.join("theirs");
    repo(&mine, &["alpha", "beta", "feature-one", "feature-two"]);
    repo(&theirs, &["secret-branch"]);
    let secret_tree = base.join("secret tree");
    git(
        &theirs,
        &[
            "worktree",
            "add",
            "-q",
            secret_tree.to_str().unwrap(),
            "secret-branch",
        ],
    );
    let projects = Projects::open(ProjectsOptions::for_data_dir(&data)).unwrap();
    for (id, root) in [("mine", &mine), ("theirs", &theirs)] {
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id),
                title: ProjectText::parse(id).unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    }
    drop(projects);
    let (store, _) = LaneAStore::open(&data).unwrap();
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex", "modelSelection":{"instanceId":"codex","model":"test"}, "runtimeMode":"full-access", "cwd":"/"})).unwrap();
    let create = |id: &str, project: &str, parent: Option<&str>| {
        store
            .create(
                &ThreadId::from(id),
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::Worker,
                    title: id.into(),
                    project_id: Some(ProjectId::new(project)),
                    bot_id: None,
                    parent: parent.map(|p| ParentRef {
                        thread_id: ThreadId::from(p),
                        by_item_id: ItemId::new("spawn"),
                        wake_policy: Default::default(),
                    }),
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: engine.clone(),
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    };
    create("caller", "mine", None);
    create("child", "mine", Some("caller"));
    create("stranger", "theirs", None);
    let secret: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":theirs, "worktreePath":secret_tree, "branch":"secret-branch", "baseRef":null, "managed":true, "preparation":null})).unwrap();
    store
        .append(
            &ThreadId::from("stranger"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(secret)),
                ..Default::default()
            }))],
        )
        .unwrap();
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), mine.display().to_string())
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            )),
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
    let list = |args: Value| {
        let args: WorktreeListArgs = serde_json::from_value(args).unwrap();
        let host = &host;
        let caller = &caller;
        async move { serde_json::to_value(host.mcp().worktree_list(caller, args).await).unwrap() }
    };
    let names = |result: &Value| -> Vec<String> {
        result["value"]["refs"]
            .as_array()
            .unwrap_or_else(|| panic!("expected refs: {result}"))
            .iter()
            .map(|r| r["name"].as_str().unwrap().to_owned())
            .collect()
    };

    // Another project's thread: refused, and the answer carries no refs or paths of it.
    let refused = list(json!({"threadId":"stranger"})).await;
    assert_eq!(refused["status"], "error", "{refused}");
    assert_eq!(refused["error"]["reason"], "not_your_child", "{refused}");
    assert!(refused.get("value").is_none(), "{refused}");
    let text = refused.to_string();
    assert!(
        !text.contains("secret") && !text.contains(theirs.to_str().unwrap()),
        "{refused}"
    );
    let missing = list(json!({"threadId":"nobody"})).await;
    assert_eq!(missing["error"]["reason"], "thread_not_found", "{missing}");

    // The caller's own thread and its own child are listed.
    let own = list(json!({})).await;
    assert!(names(&own).contains(&"alpha".to_owned()), "{own}");
    let child = list(json!({"threadId":"child"})).await;
    assert_eq!(names(&child), names(&own), "{child}");
    let explicit_own = list(json!({"threadId":"caller"})).await;
    assert_eq!(names(&explicit_own), names(&own));

    // The query filters through the handler.
    let filtered = list(json!({"threadId":"child", "query":"feature"})).await;
    assert_eq!(
        names(&filtered),
        ["feature-one", "feature-two"],
        "{filtered}"
    );
    assert_eq!(filtered["value"]["totalCount"], 2);

    // A short page answers a cursor to the next one, and that cursor continues the list.
    let total = names(&own).len();
    assert_eq!(total, 5, "{own}");
    let first = list(json!({"limit":2})).await;
    assert_eq!(names(&first).len(), 2, "{first}");
    assert_eq!(first["value"]["nextCursor"], 2, "{first}");
    assert_eq!(first["value"]["totalCount"], 5);
    let second = list(json!({"limit":2, "cursor":2})).await;
    assert_eq!(second["value"]["nextCursor"], 4, "{second}");
    let last = list(json!({"limit":2, "cursor":4})).await;
    assert_eq!(last["value"]["nextCursor"], Value::Null, "{last}");
    let paged: Vec<String> = [first, second, last].iter().flat_map(names).collect();
    assert_eq!(paged, names(&own));
}

/// worktree.inventory and the worktree.cleanup preview list only worktrees of the caller's
/// projects: its own thread's project and its own direct children's projects. Another project's
/// repository given as repo is refused; a caller with no project sees nothing.
#[tokio::test]
async fn inventory_and_cleanup_preview_show_only_the_callers_projects() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let data = base.join("data");
    let a = base.join("repo-a");
    let b = base.join("repo-b");
    repo(&a, &["a-branch"]);
    repo(&b, &["b-branch"]);
    let a_tree = base.join("a-tree");
    let b_tree = base.join("b-tree");
    git(
        &a,
        &[
            "worktree",
            "add",
            "-q",
            a_tree.to_str().unwrap(),
            "a-branch",
        ],
    );
    git(
        &b,
        &[
            "worktree",
            "add",
            "-q",
            b_tree.to_str().unwrap(),
            "b-branch",
        ],
    );
    let projects = Projects::open(ProjectsOptions::for_data_dir(&data)).unwrap();
    for (id, root) in [("a", &a), ("b", &b)] {
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id),
                title: ProjectText::parse(id).unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    }
    drop(projects);
    let (store, _) = LaneAStore::open(&data).unwrap();
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex", "modelSelection":{"instanceId":"codex","model":"test"}, "runtimeMode":"full-access", "cwd":"/"})).unwrap();
    let create = |id: &str, project: Option<&str>, parent: Option<&str>| {
        store
            .create(
                &ThreadId::from(id),
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::Worker,
                    title: id.into(),
                    project_id: project.map(ProjectId::new),
                    bot_id: None,
                    parent: parent.map(|p| ParentRef {
                        thread_id: ThreadId::from(p),
                        by_item_id: ItemId::new("spawn"),
                        wake_policy: Default::default(),
                    }),
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: engine.clone(),
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    };
    create("in-a", Some("a"), None);
    create("parent", None, None);
    create("child-in-b", Some("b"), Some("parent"));
    create("loner", None, None);
    // A foreign-project thread whose workspace sits inside A's checkout/worktree (e.g. a nested
    // monorepo project) must never leak its thread id or title to Project A's caller in either
    // worktree.inventory or worktree.cleanup preview.
    let nested_ws: ThreadWorkspace = serde_json::from_value(json!({
        "mode": "worktree",
        "root": a,
        "worktreePath": a_tree,
        "branch": "a-branch",
        "baseRef": null,
        "managed": true,
        "preparation": null
    }))
    .unwrap();
    store
        .create(
            &ThreadId::from("stranger-nested"),
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "Confidential client X deal".into(),
                project_id: Some(ProjectId::new("b")),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(nested_ws),
                client_request_id: None,
                request_hash: None,
                engine: engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), a.display().to_string())
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            )),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    let caller = |id: &str| Caller {
        process_generation: 1,
        thread_id: ThreadId::from(id),
        run_id: RunId::from("run"),
        kind: ThreadKind::Worker,
    };
    let inventory = |id: &'static str, repo: Option<&Path>| {
        let args = WorktreeInventoryArgs {
            repo: repo.map(|r| r.display().to_string()),
        };
        let host = &host;
        let caller = caller(id);
        async move { serde_json::to_value(host.mcp().worktree_inventory(&caller, args).await).unwrap() }
    };
    let preview = |id: &'static str, repo: Option<&Path>| {
        let args = WorktreeCleanupArgs {
            repo: repo.map(|r| r.display().to_string()),
            dry_run: true,
            client_request_id: format!("sweep-{id}"),
        };
        let host = &host;
        let caller = caller(id);
        async move { serde_json::to_value(host.mcp().worktree_cleanup(&caller, args).await).unwrap() }
    };
    let inventory_paths = |result: &Value| -> Vec<String> {
        result["value"]["worktrees"]
            .as_array()
            .unwrap_or_else(|| panic!("expected worktrees: {result}"))
            .iter()
            .map(|e| e["path"].as_str().unwrap().to_owned())
            .collect()
    };
    let preview_paths = |result: &Value| -> Vec<String> {
        ["removed", "kept"]
            .iter()
            .flat_map(|list| {
                result["value"][list]
                    .as_array()
                    .unwrap_or_else(|| panic!("expected {list}: {result}"))
                    .clone()
            })
            .map(|e| e["path"].as_str().unwrap().to_owned())
            .collect()
    };
    let path = |p: &Path| p.to_str().unwrap().to_owned();

    // A caller in project A sees A's worktrees and none of B's, in both tools, and never sees
    // metadata of a foreign-project thread whose workspace sits inside A's tree.
    let inv_a = inventory("in-a", None).await;
    let inv_a_text = inv_a.to_string();
    assert!(
        !inv_a_text.contains("stranger-nested")
            && !inv_a_text.contains("Confidential client X deal"),
        "foreign thread metadata leaked in worktree.inventory: {inv_a}"
    );
    let seen = inventory_paths(&inv_a);
    assert!(
        seen.contains(&path(&a_tree)) && seen.contains(&path(&a)),
        "{seen:?}"
    );
    assert!(
        !seen.contains(&path(&b_tree)) && !seen.contains(&path(&b)),
        "{seen:?}"
    );
    let prev_a = preview("in-a", None).await;
    let prev_a_text = prev_a.to_string();
    assert!(
        !prev_a_text.contains("stranger-nested")
            && !prev_a_text.contains("Confidential client X deal"),
        "foreign thread metadata leaked in worktree.cleanup preview: {prev_a}"
    );
    let swept = preview_paths(&prev_a);
    assert!(swept.contains(&path(&a_tree)), "{swept:?}");
    assert!(!swept.contains(&path(&b_tree)), "{swept:?}");
    // Its own repository by name still answers.
    let own = inventory_paths(&inventory("in-a", Some(&a)).await);
    assert!(own.contains(&path(&a_tree)), "{own:?}");

    // B's repository, a folder inside B's worktree, or a `..` escape to a nonexistent path under
    // B given as repo is refused in both tools before git runs.
    let escaped_missing = a.join("../repo-b/nonexistent");
    for repo in [b.as_path(), b_tree.as_path(), escaped_missing.as_path()] {
        for refused in [
            inventory("in-a", Some(repo)).await,
            preview("in-a", Some(repo)).await,
        ] {
            assert_eq!(refused["status"], "error", "{refused}");
            assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
            assert_eq!(refused["error"]["reason"], "not_your_project", "{refused}");
            assert!(!refused.to_string().contains(&path(&b_tree)), "{refused}");
        }
    }

    // A direct child's project counts: the parent (no project itself) sees B only.
    let parent = inventory_paths(&inventory("parent", None).await);
    assert!(parent.contains(&path(&b_tree)), "{parent:?}");
    assert!(!parent.contains(&path(&a_tree)), "{parent:?}");
    // The child itself sees its own project B.
    let child = inventory_paths(&inventory("child-in-b", None).await);
    assert!(child.contains(&path(&b_tree)) && !child.contains(&path(&a_tree)));

    // No project and no children: empty lists, and any repo is refused.
    assert!(inventory_paths(&inventory("loner", None).await).is_empty());
    assert!(preview_paths(&preview("loner", None).await).is_empty());
    let refused = inventory("loner", Some(&a)).await;
    assert_eq!(refused["error"]["reason"], "not_your_project", "{refused}");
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
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "finished".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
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
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "finished kept".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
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
                    model_unavailable: None,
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
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let caller_id = ThreadId::from("live-caller");
    store
        .create(
            &caller_id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Bot,
                title: "caller".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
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
        HostOptions::new(data.clone(), 1, "token".into(), root.display().to_string())
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            )),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: caller_id.clone(),
        run_id: RunId::from("run"),
        kind: ThreadKind::Worker,
    };
    let refs = value(
        host.mcp()
            .worktree_list(
                &caller,
                WorktreeListArgs {
                    thread_id: None,
                    query: None,
                    cursor: None,
                    limit: None,
                    ref_kind: None,
                    include_matching_remote_refs: None,
                },
            )
            .await,
    );
    let branches = refs["refs"].as_array().unwrap();
    assert!(
        branches
            .iter()
            .any(|r| r["name"] == "clean" && r["worktreePath"] == clean.to_str().unwrap())
    );
    // Listed from the caller's own worktree, so its branch is the current one.
    assert!(branches.iter().any(|r| r["name"] == "busy"
        && r["worktreePath"] == busy.to_str().unwrap()
        && r["current"] == true));
    assert!(
        branches
            .iter()
            .any(|r| r["name"] == "spaced" && r["worktreePath"] == spaced.to_str().unwrap())
    );
    assert_eq!(refs["isRepo"], true);
    assert_eq!(refs["nextCursor"], serde_json::Value::Null);
    let inventory = value(
        host.mcp()
            .worktree_inventory(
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
        host.mcp()
            .worktree_cleanup(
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
            if let Some(grant) = token.as_deref().and_then(|t| host.mcp().grant(t))
                && let Ok(caller) = host.mcp().caller(&grant).await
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
        reason(
            host.mcp()
                .worktree_remove(&ended, input(&clean, false))
                .await
        ),
        "no_active_run"
    );
    assert!(clean.exists());
    assert_eq!(
        reason(host.mcp().worktree_remove(&live, input(&root, false)).await),
        "main_checkout"
    );
    assert_eq!(
        reason(host.mcp().worktree_remove(&live, input(&busy, false)).await),
        "busy"
    );
    assert_eq!(
        reason(
            host.mcp()
                .worktree_remove(&live, input(&dirty, false))
                .await
        ),
        "unsaved_work"
    );
    assert!(dirty.join("draft").exists());
    let delete = |path: &Path| WorktreeRemoveArgs {
        delete_branch: Some(true),
        force: Some(true),
        ..input(path, true)
    };
    assert_eq!(
        reason(host.mcp().worktree_remove(&live, delete(&default)).await),
        "default_branch"
    );
    assert_eq!(
        reason(host.mcp().worktree_remove(&live, delete(&spaced)).await),
        "unsaved_work"
    );
    assert!(default.exists() && spaced.exists());
    #[cfg(unix)]
    {
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&managed, &alias).unwrap();
        assert_eq!(
            reason(
                host.mcp()
                    .worktree_remove(&live, input(&alias.join("clean"), false))
                    .await
            ),
            "invalid_request"
        );
        assert!(clean.exists());
    }
    let removed = value(
        host.mcp()
            .worktree_remove(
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
        !goat2_host_testkit::git()
            .current_dir(&root)
            .args(["show-ref", "--verify", "--quiet", "refs/heads/clean"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(removed["path"], clean.to_str().unwrap());
    assert!(!clean.exists());
    let inventory = value(
        host.mcp()
            .worktree_inventory(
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
    let sweep = managed.join("sweep");
    let locked = managed.join("locked");
    git(
        &root,
        &["worktree", "add", "-qb", "sweep", sweep.to_str().unwrap()],
    );
    git(
        &root,
        &["worktree", "add", "-qb", "locked", locked.to_str().unwrap()],
    );
    // A finished thread's warm engine owns a real process whose cwd is the candidate.
    #[cfg(unix)]
    let mut foreign = {
        let foreign = managed.join("foreign-holder");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-qb",
                "foreign-holder",
                foreign.to_str().unwrap(),
            ],
        );
        let sweep_id = ThreadId::from("sweep-idle-engine");
        let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex", "modelSelection":{"instanceId":"codex","model":"test"}, "runtimeMode":"full-access", "cwd":sweep})).unwrap();
        let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":sweep, "branch":"sweep", "baseRef":null, "managed":true, "preparation":null})).unwrap();
        host.store()
            .create(
                &sweep_id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::Worker,
                    title: "sweep idle engine".into(),
                    project_id: Some(ProjectId::new("project")),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: Some(workspace),
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let child = tokio::process::Command::new("sleep")
            .arg("600")
            .current_dir(&sweep)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        fake.set_pgid(&sweep_id, i32::try_from(pid).unwrap());
        fake.set_shutdown_child(&sweep_id, child);
        host.command(serde_json::from_value(json!({"type":"send_input", "reqId":"sweep-run", "clientRequestId":"sweep-run", "threadId":sweep_id, "text":"go", "mode":"followup"})).unwrap()).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while fake.active_turn(&sweep_id).is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(fake.finish_turn(&sweep_id, "done"));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while host.store().card(&sweep_id).unwrap().status
                != goat2_contracts::ThreadStatus::Idle
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let foreign_child = tokio::process::Command::new("sleep")
            .arg("600")
            .current_dir(&foreign)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        (foreign, foreign_child, sweep_id)
    };
    let queued = managed.join("queued");
    git(
        &root,
        &["worktree", "add", "-qb", "queued", queued.to_str().unwrap()],
    );
    let queued_id = ThreadId::from("sweep-queued-engine");
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex", "modelSelection":{"instanceId":"codex","model":"test"}, "runtimeMode":"full-access", "cwd":queued})).unwrap();
    let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":queued, "branch":"queued", "baseRef":null, "managed":true, "preparation":null})).unwrap();
    host.store()
        .create(
            &queued_id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "queued engine".into(),
                project_id: Some(ProjectId::new("project")),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(workspace),
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    host.command(serde_json::from_value(json!({"type":"send_input", "reqId":"queued-first", "clientRequestId":"queued-first", "threadId":queued_id, "text":"go", "mode":"followup"})).unwrap()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while fake.active_turn(&queued_id).is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    host.command(serde_json::from_value(json!({"type":"send_input", "reqId":"queued-second", "clientRequestId":"queued-second", "threadId":queued_id, "text":"later", "mode":"followup"})).unwrap()).await.unwrap();
    host.command(serde_json::from_value(json!({"type":"stop_thread", "reqId":"queued-stop", "clientRequestId":"queued-stop", "threadId":queued_id})).unwrap()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host
            .store()
            .card(&queued_id)
            .unwrap()
            .active_run_id
            .is_some()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        host.store().fold(&queued_id).unwrap().queued_inputs.len(),
        1
    );
    let scratch = goat2_host::worktree::directory::scratch_dir(
        &goat2_host::worktree::directory::scratch_root(&data.join("worktrees")),
        &sweep,
    );
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(scratch.join("keep"), "outside the sweep").unwrap();
    git(&root, &["worktree", "lock", locked.to_str().unwrap()]);
    #[cfg(unix)]
    {
        let mut intruder = tokio::process::Command::new("sleep")
            .arg("600")
            .current_dir(&sweep)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let guarded = value(
            host.mcp()
                .worktree_cleanup(
                    &live,
                    WorktreeCleanupArgs {
                        repo: Some(root.display().to_string()),
                        dry_run: false,
                        client_request_id: "foreign-with-engine".into(),
                    },
                )
                .await,
        );
        assert!(
            guarded["kept"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["path"] == sweep.to_str().unwrap()),
            "{guarded}"
        );
        assert!(!fake.calls().iter().any(
            |call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &foreign.2)
        ));
        intruder.kill().await.unwrap();
        intruder.wait().await.unwrap();
    }
    let result = value(
        host.mcp()
            .worktree_cleanup(
                &live,
                WorktreeCleanupArgs {
                    repo: Some(root.display().to_string()),
                    dry_run: false,
                    client_request_id: "actual-sweep".into(),
                },
            )
            .await,
    );
    let entry = |list: &str, path: &Path| {
        result[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == path.to_str().unwrap())
    };
    assert!(entry("removed", &sweep).is_some(), "{result}");
    assert!(entry("kept", &queued).is_some(), "{result}");
    assert!(
        !fake.calls().iter().any(
            |call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &queued_id)
        )
    );
    #[cfg(unix)]
    {
        assert!(fake.calls().iter().any(
            |call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &foreign.2)
        ));
        assert!(
            entry("kept", &foreign.0).unwrap()["reason"]
                .as_str()
                .unwrap()
                .contains("process is using"),
            "{result}"
        );
        assert!(
            !entry("kept", &foreign.0).unwrap()["reason"]
                .as_str()
                .unwrap()
                .contains("InUse(")
        );
        assert!(foreign.0.exists());
    }
    assert!(
        entry("kept", &locked).unwrap()["reason"]
            .as_str()
            .unwrap()
            .contains("locked"),
        "{result}"
    );
    assert!(
        entry("kept", &dirty).unwrap()["reason"]
            .as_str()
            .unwrap()
            .contains("uncommitted"),
        "{result}"
    );
    assert!(entry("kept", &spaced).is_some(), "{result}");
    assert!(entry("kept", &busy).is_some(), "{result}");
    assert!(!sweep.exists() && locked.exists() && root.exists());
    assert!(scratch.join("keep").exists());
    assert!(
        goat2_host_testkit::git()
            .current_dir(&root)
            .args(["show-ref", "--verify", "--quiet", "refs/heads/sweep"])
            .status()
            .unwrap()
            .success()
    );
    let kept = value(host.mcp().worktree_remove(&live, input(&dirty, true)).await);
    assert_eq!(kept["removed"], true);
    assert!(kept["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("Thread finished-kept still points at this path; the removed worktree's branch was kept")));
    assert!(!dirty.exists());
    #[cfg(unix)]
    {
        foreign.1.kill().await.unwrap();
        foreign.1.wait().await.unwrap();
    }
    host.shutdown().await;
}
