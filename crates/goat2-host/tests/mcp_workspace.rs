// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use goat2_contracts::{
    EngineConfig, FollowUpMode, ItemId, LogEvent, ParentRef, ProjectId, ProjectText, RunId,
    ThreadChanged, ThreadCreated, ThreadId, ThreadKind, ThreadWorkspace,
};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, WorkspaceListArgs, WorkspaceReadArgs, WorkspaceSearchArgs,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::projects::{ProjectCreate, Projects, ProjectsOptions};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use serde_json::{Value, json};
use std::sync::Arc;

fn value(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}
fn failure(result: SurfaceResult) -> Value {
    serde_json::to_value(result).unwrap()["error"].clone()
}
fn read(path: &str) -> WorkspaceReadArgs {
    WorkspaceReadArgs {
        host: None,
        path: path.into(),
        project_id: None,
        thread_id: None,
        offset: None,
        max_bytes: None,
    }
}
fn add_thread(store: &LaneAStore, id: &str, root: &std::path::Path, parent: Option<&str>) {
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex", "modelSelection":{"instanceId":"codex","model":"test"}, "runtimeMode":"full-access", "cwd":"/"})).unwrap();
    let thread = ThreadId::from(id);
    store
        .create(
            &thread,
            ThreadCreated {
                capability_ceiling: None,
                kind: if parent.is_some() {
                    ThreadKind::Worker
                } else {
                    ThreadKind::Bot
                },
                title: id.into(),
                project_id: Some(ProjectId::new("own")),
                bot_id: None,
                parent: parent.map(|p| ParentRef {
                    thread_id: ThreadId::from(p),
                    by_item_id: ItemId::from("item"),
                    wake_policy: Default::default(),
                }),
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
    let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":root, "worktreePath":null, "branch":null, "baseRef":null, "managed":false, "preparation":null})).unwrap();
    store
        .append(
            &thread,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(workspace)),
                ..Default::default()
            }))],
        )
        .unwrap();
}

#[tokio::test]
async fn workspace_reads_lists_and_authorizes_real_files() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let root = tmp.path().join("root");
    let child_root = tmp.path().join("child");
    let other_root = tmp.path().join("other");
    for dir in [&data, &root, &child_root, &other_root] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(root.join("file.txt"), "abcdefghij").unwrap();
    std::fs::write(root.join("binary"), b"abc\0def").unwrap();
    std::fs::write(child_root.join("child.txt"), "child data").unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/config"), "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other_root, root.join("escape")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("absent"), root.join("dangling")).unwrap();
    let projects = Projects::open(ProjectsOptions::for_data_dir(&data)).unwrap();
    for (id, path) in [("own", &root), ("other", &other_root)] {
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id),
                title: ProjectText::parse(id).unwrap(),
                workspace_root: path.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    }
    drop(projects);
    let (store, _) = LaneAStore::open(&data).unwrap();
    add_thread(&store, "caller", &root, None);
    add_thread(&store, "child", &child_root, Some("caller"));
    let child_workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":child_root, "branch":"child", "baseRef":null, "managed":true, "preparation":null})).unwrap();
    store
        .append(
            &ThreadId::from("child"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(child_workspace)),
                ..Default::default()
            }))],
        )
        .unwrap();
    add_thread(&store, "stranger", &other_root, None);
    // A managed worktree under <data>/worktrees is readable; elsewhere in the data folder is not.
    let managed = data.join("worktrees").join("own").join("managed-child");
    let private = data.join("private");
    for (id, dir) in [("managed", &managed), ("private", &private)] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("note.txt"), "inside data").unwrap();
        add_thread(&store, id, dir, Some("caller"));
        let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":dir, "branch":id, "baseRef":null, "managed":true, "preparation":null})).unwrap();
        store
            .append(
                &ThreadId::from(id),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    workspace: Some(Some(workspace)),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }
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
        kind: ThreadKind::Bot,
    };
    let mut in_managed = read("note.txt");
    in_managed.thread_id = Some(ThreadId::from("managed"));
    assert_eq!(
        value(host.mcp().workspace_read(&caller, in_managed).await)["contents"],
        "inside data"
    );
    let mut in_private = read("note.txt");
    in_private.thread_id = Some(ThreadId::from("private"));
    assert_eq!(
        failure(host.mcp().workspace_read(&caller, in_private).await)["reason"],
        "workspace_path_outside_root"
    );
    let full = value(host.mcp().workspace_read(&caller, read("file.txt")).await);
    assert_eq!(full["contents"], "abcdefghij");
    assert_eq!(full["eof"], true);
    assert!(full["version"].is_string());
    let mut page = read("file.txt");
    page.max_bytes = Some(4);
    let first = value(host.mcp().workspace_read(&caller, page.clone()).await);
    assert_eq!(first["contents"], "abcd");
    assert_eq!(first["nextOffset"], 4);
    assert_eq!(first["eof"], false);
    assert!(first.get("version").is_none());
    page.offset = Some(4);
    let second = value(host.mcp().workspace_read(&caller, page.clone()).await);
    assert_eq!(second["contents"], "efgh");
    assert!(second.get("version").is_none());
    page.offset = Some(8);
    let last = value(host.mcp().workspace_read(&caller, page).await);
    assert_eq!(last["contents"], "ij");
    assert_eq!(last["nextOffset"], 10);
    assert_eq!(last["eof"], true);
    assert!(last.get("version").is_none());
    assert_eq!(
        failure(host.mcp().workspace_read(&caller, read("missing")).await)["reason"],
        "not_found"
    );
    let binary = failure(host.mcp().workspace_read(&caller, read("binary")).await);
    assert_eq!(binary["reason"], "binary_file");
    assert_eq!(binary["details"]["non_text_reason"], "binary_file");
    assert_eq!(
        failure(
            host.mcp()
                .workspace_read(&caller, read(".git/config"))
                .await
        )["reason"],
        "invalid_params"
    );
    #[cfg(unix)]
    assert_eq!(
        failure(host.mcp().workspace_read(&caller, read("escape/a")).await)["reason"],
        "invalid_workspace_path"
    );
    #[cfg(unix)]
    assert_eq!(
        failure(host.mcp().workspace_read(&caller, read("dangling")).await)["reason"],
        "invalid_workspace_path"
    );
    let mut child = read("child.txt");
    child.thread_id = Some(ThreadId::from("child"));
    assert_eq!(
        value(host.mcp().workspace_read(&caller, child).await)["contents"],
        "child data"
    );
    let mut stranger = read("file.txt");
    stranger.thread_id = Some(ThreadId::from("stranger"));
    assert_eq!(
        failure(host.mcp().workspace_read(&caller, stranger).await)["reason"],
        "not_your_child"
    );
    let mut project = read("file.txt");
    project.project_id = Some(ProjectId::new("own"));
    assert_eq!(
        value(host.mcp().workspace_read(&caller, project.clone()).await)["contents"],
        "abcdefghij"
    );
    project.project_id = Some(ProjectId::new("other"));
    assert_eq!(
        failure(host.mcp().workspace_read(&caller, project).await)["reason"],
        "not_your_project"
    );
    let mut search = WorkspaceSearchArgs {
        host: None,
        project_id: None,
        thread_id: None,
        query: "file".into(),
        limit: None,
        kind: None,
        case_sensitive: None,
        whole_word: None,
        use_regex: None,
    };
    let names = value(host.mcp().workspace_search(&caller, search.clone()).await);
    assert!(
        names["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == "file.txt")
    );
    search.query = "git".into();
    let names = value(host.mcp().workspace_search(&caller, search.clone()).await);
    assert!(
        names["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| !e["path"].as_str().unwrap().contains(".git"))
    );
    search.query = "abcdefghij".into();
    search.kind = Some("content".into());
    let contents = value(host.mcp().workspace_search(&caller, search.clone()).await);
    assert!(
        contents["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["path"] == "file.txt" && m["lineNumber"] == 1)
    );
    search.kind = None;
    search.query = "child".into();
    search.thread_id = Some(ThreadId::from("child"));
    assert!(
        value(host.mcp().workspace_search(&caller, search.clone()).await)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == "child.txt")
    );
    search.thread_id = Some(ThreadId::from("stranger"));
    assert_eq!(
        failure(host.mcp().workspace_search(&caller, search.clone()).await)["reason"],
        "not_your_child"
    );
    search.thread_id = None;
    search.project_id = Some(ProjectId::new("other"));
    assert_eq!(
        failure(host.mcp().workspace_search(&caller, search).await)["reason"],
        "not_your_project"
    );
    let listing = value(
        host.mcp()
            .workspace_list(
                &caller,
                WorkspaceListArgs {
                    host: None,
                    project_id: None,
                    thread_id: None,
                    path: None,
                    limit: None,
                    cursor: None,
                },
            )
            .await,
    );
    let entries = listing["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e["path"] == "file.txt"));
    assert!(
        !entries
            .iter()
            .any(|e| e["path"] == ".git" || e["path"] == "escape")
    );
    let mut listing_args = WorkspaceListArgs {
        host: None,
        project_id: None,
        thread_id: None,
        path: None,
        limit: Some(1),
        cursor: None,
    };
    let first_page = value(
        host.mcp()
            .workspace_list(&caller, listing_args.clone())
            .await,
    );
    assert_eq!(first_page["entries"].as_array().unwrap().len(), 1);
    assert_eq!(first_page["truncated"], true);
    listing_args.cursor = Some(first_page["nextCursor"].as_str().unwrap().to_owned());
    let next_page = value(
        host.mcp()
            .workspace_list(&caller, listing_args.clone())
            .await,
    );
    assert_eq!(next_page["entries"].as_array().unwrap().len(), 1);
    assert_ne!(
        first_page["entries"][0]["path"],
        next_page["entries"][0]["path"]
    );
    assert_eq!(next_page["truncated"], false);
    listing_args.thread_id = Some(ThreadId::from("child"));
    assert_eq!(
        failure(host.mcp().workspace_list(&caller, listing_args).await)["reason"],
        "invalid_params"
    );
    // A missing directory is not_found; a link out of the workspace or into .git is refused.
    for (path, reason) in [
        ("no-such-dir", "not_found"),
        ("escape", "invalid_workspace_path"),
        ("dangling", "invalid_workspace_path"),
    ] {
        let args = WorkspaceListArgs {
            host: None,
            project_id: None,
            thread_id: None,
            path: Some(path.into()),
            limit: None,
            cursor: None,
        };
        assert_eq!(
            failure(host.mcp().workspace_list(&caller, args).await)["reason"],
            reason,
            "{path}"
        );
    }
    // Additional read fixtures go after the exact two-page listing assertions.
    std::fs::write(root.join("korean.txt"), b"\xc7\xd1\xb1\xdb \x81\x41").unwrap();
    let korean = value(host.mcp().workspace_read(&caller, read("korean.txt")).await);
    assert_eq!(korean["contents"], "한글 갂");
    assert_eq!(korean["textFormat"]["encoding"], "unsupported");
    std::fs::write(root.join("invalid.txt"), [0xff, 0xfe]).unwrap();
    let invalid = failure(
        host.mcp()
            .workspace_read(&caller, read("invalid.txt"))
            .await,
    );
    assert_eq!(
        invalid["details"]["non_text_reason"],
        "unsupported_text_format"
    );
}

#[tokio::test]
async fn workspace_write_is_conditional_and_authorized() {
    use goat2_contracts::RuntimeMode;
    use goat2_host::api::WorkspaceWriteArgs;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let root = tmp.path().join("root");
    let managed = data.join("worktrees/own/child");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&managed).unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/config"), "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(tmp.path(), root.join("escape")).unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    add_thread(&store, "caller", &root, None);
    add_thread(&store, "managed", &managed, Some("caller"));
    add_thread(&store, "approval", &root, None);
    store
        .append(
            &ThreadId::from("approval"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                runtime_mode: Some(RuntimeMode::ApprovalRequired),
                ..Default::default()
            }))],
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
        kind: ThreadKind::Bot,
    };
    let mut args = WorkspaceWriteArgs {
        project_id: None,
        thread_id: None,
        path: "note".into(),
        contents: "first".into(),
        expected_version: None,
        text_format: None,
        client_request_id: "key".into(),
    };
    let created = value(host.mcp().workspace_write(&caller, args.clone()).await);
    assert!(created["version"].is_string());
    assert_eq!(
        failure(host.mcp().workspace_write(&caller, args.clone()).await)["code"],
        "conflict"
    );
    assert_eq!(std::fs::read(root.join("note")).unwrap(), b"first");
    let read_version = value(host.mcp().workspace_read(&caller, read("note")).await)["version"]
        .as_str()
        .unwrap()
        .to_owned();
    args.expected_version = Some(read_version);
    args.contents = "second".into();
    value(host.mcp().workspace_write(&caller, args.clone()).await);
    args.contents = "stale".into();
    assert_eq!(
        failure(host.mcp().workspace_write(&caller, args.clone()).await)["code"],
        "conflict"
    );
    assert_eq!(std::fs::read(root.join("note")).unwrap(), b"second");
    args.expected_version = None;
    args.path = ".git/config".into();
    assert_eq!(
        failure(host.mcp().workspace_write(&caller, args.clone()).await)["reason"],
        "invalid_params"
    );
    #[cfg(unix)]
    {
        args.path = "escape/out".into();
        assert_eq!(
            failure(host.mcp().workspace_write(&caller, args.clone()).await)["reason"],
            "invalid_workspace_path"
        );
    }
    args.path = "note".into();
    args.project_id = Some(ProjectId::new("other"));
    assert_eq!(
        failure(host.mcp().workspace_write(&caller, args.clone()).await)["reason"],
        "not_your_project"
    );
    args.project_id = None;
    args.thread_id = Some(ThreadId::from("managed"));
    value(host.mcp().workspace_write(&caller, args.clone()).await);
    assert_eq!(std::fs::read(managed.join("note")).unwrap(), b"stale");
    args.thread_id = None;
    let approval = Caller {
        process_generation: 1,
        thread_id: ThreadId::from("approval"),
        ..caller
    };
    assert_eq!(
        failure(host.mcp().workspace_write(&approval, args).await)["reason"],
        "edit_mode_required"
    );
}

/// Pre-merge review rounds 1-3: a workspace that contains the host data folder (a project rooted at
/// the home folder, with GOAT's data under it) never shows that folder to agents, managed worktrees
/// included, and cannot be searched; a workspace in the private part of the data folder is refused
/// outright; a thread whose own workspace is a managed worktree uses it normally.
#[tokio::test]
async fn a_workspace_containing_the_data_folder_never_exposes_it() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = home.join(".goat2");
    std::fs::create_dir_all(data.join("worktrees/own/wt")).unwrap();
    std::fs::write(data.join("secret-token.txt"), "private").unwrap();
    std::fs::write(data.join("worktrees/own/wt/kept.txt"), "worktree").unwrap();
    std::fs::write(home.join("notes.txt"), "mine").unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    add_thread(&store, "caller", &home, None);
    add_thread(&store, "wt-thread", &data.join("worktrees/own/wt"), None);
    add_thread(&store, "inside-data", &data, None);
    add_thread(&store, "container", &data.join("worktrees"), None);
    add_thread(&store, "project-dir", &data.join("worktrees/own"), None);
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), home.display().to_string()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    let as_thread = |id: &str| Caller {
        process_generation: 1,
        thread_id: ThreadId::from(id),
        run_id: RunId::from("run"),
        kind: ThreadKind::Bot,
    };
    let list = |path: Option<&str>| WorkspaceListArgs {
        host: None,
        project_id: None,
        thread_id: None,
        path: path.map(Into::into),
        limit: None,
        cursor: None,
    };
    let search = |query: &str, kind: &str| WorkspaceSearchArgs {
        host: None,
        project_id: None,
        thread_id: None,
        query: query.into(),
        limit: None,
        kind: Some(kind.into()),
        case_sensitive: None,
        whole_word: None,
        use_regex: None,
    };
    let refused = "workspace_path_outside_root";
    let no_search = "workspace_contains_host_data";

    // The home workspace: its own files show; the data folder never does.
    let caller = as_thread("caller");
    let top = value(host.mcp().workspace_list(&caller, list(None)).await);
    let names: Vec<_> = top["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"notes.txt".to_owned()), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with(".goat2")), "{names:?}");
    // A missing private folder answers like an existing one: no existence oracle (review B P2).
    for path in [".goat2", ".goat2/worktrees/own/wt", ".goat2/no-such-dir"] {
        let answer = failure(host.mcp().workspace_list(&caller, list(Some(path))).await);
        assert_eq!(answer["reason"], refused, "{path}");
    }
    for path in [
        ".goat2/secret-token.txt",
        ".goat2/worktrees/own/wt/kept.txt",
    ] {
        let answer = failure(host.mcp().workspace_read(&caller, read(path)).await);
        assert_eq!(answer["reason"], refused, "{path}");
    }
    // Search walks the workspace without entering the data folder (files::search excluding):
    // own files are found; nothing from the data folder, and truncated says nothing about it.
    for (query, kind, own) in [
        ("notes", "name", true),
        ("mine", "content", true),
        ("secret-token", "name", false),
        ("private", "content", false),
        ("kept", "name", false),
        ("worktree", "content", false),
    ] {
        let found = value(
            host.mcp()
                .workspace_search(&caller, search(query, kind))
                .await,
        );
        let text = found.to_string();
        assert_eq!(text.contains("notes.txt"), own, "{kind} {query}: {found}");
        assert!(!text.contains(".goat2"), "{kind} {query}: {found}");
        assert_eq!(found["truncated"], false, "{kind} {query}: {found}");
    }
    let write = goat2_host::api::WorkspaceWriteArgs {
        project_id: None,
        thread_id: None,
        path: ".goat2/planted.txt".into(),
        contents: "x".into(),
        expected_version: None,
        text_format: None,
        client_request_id: "k".into(),
    };
    assert_eq!(
        failure(host.mcp().workspace_write(&caller, write).await)["reason"],
        refused
    );
    assert!(!data.join("planted.txt").exists());

    // A managed worktree that is the thread's own workspace works normally.
    let worktree = as_thread("wt-thread");
    let own = value(host.mcp().workspace_list(&worktree, list(None)).await);
    assert_eq!(own["entries"][0]["path"], "kept.txt", "{own}");
    let kept = value(host.mcp().workspace_read(&worktree, read("kept.txt")).await);
    assert_eq!(kept["contents"], "worktree");
    let found = value(
        host.mcp()
            .workspace_search(&worktree, search("worktree", "content"))
            .await,
    );
    assert!(found.to_string().contains("kept.txt"), "{found}");

    // A workspace in the private part of the data folder: nothing listed, read or searched.
    let inner = as_thread("inside-data");
    assert_eq!(
        failure(host.mcp().workspace_list(&inner, list(None)).await)["reason"],
        refused
    );
    let secret = failure(
        host.mcp()
            .workspace_read(&inner, read("secret-token.txt"))
            .await,
    );
    assert_eq!(secret["reason"], refused);
    for kind in ["name", "content"] {
        let answer = failure(
            host.mcp()
                .workspace_search(&inner, search("secret", kind))
                .await,
        );
        assert_eq!(answer["reason"], no_search, "{kind}");
    }

    // The worktrees container and a project folder in it are not managed worktrees.
    for id in ["container", "project-dir"] {
        let thread = as_thread(id);
        let listed = failure(host.mcp().workspace_list(&thread, list(None)).await);
        assert_eq!(listed["reason"], refused, "{id}");
        let path = if id == "container" {
            "own/wt/kept.txt"
        } else {
            "wt/kept.txt"
        };
        let answer = failure(host.mcp().workspace_read(&thread, read(path)).await);
        assert_eq!(answer["reason"], refused, "{id}");
        let found = failure(
            host.mcp()
                .workspace_search(&thread, search("worktree", "content"))
                .await,
        );
        assert_eq!(found["reason"], no_search, "{id}");
        let write = goat2_host::api::WorkspaceWriteArgs {
            project_id: None,
            thread_id: None,
            path: "planted.txt".into(),
            contents: "x".into(),
            expected_version: None,
            text_format: None,
            client_request_id: id.into(),
        };
        assert_eq!(
            failure(host.mcp().workspace_write(&thread, write).await)["reason"],
            refused,
            "{id}"
        );
    }
    assert!(!data.join("worktrees/planted.txt").exists());
    assert!(!data.join("worktrees/own/planted.txt").exists());
}

/// MCP workspace tools confine to thread folders that resolve on disk: a child worktree that can be
/// traversed but not listed, one that is missing and one still being prepared are no workspace
/// (review r1 of the P0 fs_gate change: roots built from cards alone had admitted the first).
#[cfg(unix)]
#[tokio::test]
async fn workspace_tools_refuse_unreadable_missing_and_preparing_worktrees() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let root = tmp.path().join("root");
    let readable = tmp.path().join("wt-readable");
    let unreadable = tmp.path().join("wt-unreadable");
    let missing = tmp.path().join("wt-missing");
    let preparing = tmp.path().join("wt-preparing");
    for dir in [&data, &root, &readable, &unreadable, &preparing] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("note.txt"), "inside").unwrap();
    }
    let (store, _) = LaneAStore::open(&data).unwrap();
    add_thread(&store, "caller", &root, None);
    for (id, dir, preparation) in [
        ("readable", &readable, Value::Null),
        ("unreadable", &unreadable, Value::Null),
        ("missing", &missing, Value::Null),
        ("preparing", &preparing, json!("preparing")),
    ] {
        add_thread(&store, id, dir, Some("caller"));
        let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree", "root":root, "worktreePath":dir, "branch":id, "baseRef":null, "managed":true, "preparation":preparation})).unwrap();
        store
            .append(
                &ThreadId::from(id),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    workspace: Some(Some(workspace)),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }
    // Traversable, not listable: a known file inside still opens, but the folder is no workspace.
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o311)).unwrap();
    let listable = std::fs::read_dir(&unreadable).is_ok();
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
        kind: ThreadKind::Bot,
    };
    let in_thread = |id: &str| {
        let mut args = read("note.txt");
        args.thread_id = Some(ThreadId::from(id));
        args
    };
    assert_eq!(
        value(
            host.mcp()
                .workspace_read(&caller, in_thread("readable"))
                .await
        )["contents"],
        "inside"
    );
    for id in ["missing", "preparing"] {
        let refused = host.mcp().workspace_read(&caller, in_thread(id)).await;
        assert!(
            matches!(refused, SurfaceResult::Error { .. }),
            "{id}: {refused:?}"
        );
    }
    // Running as root every folder is listable; the case then proves nothing.
    if !listable {
        let refused = host
            .mcp()
            .workspace_read(&caller, in_thread("unreadable"))
            .await;
        assert!(
            matches!(refused, SurfaceResult::Error { .. }),
            "an unlistable worktree must not be a workspace: {refused:?}"
        );
    }
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o755)).unwrap();
}
