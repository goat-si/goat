//! W4-1: chat history search by scope on a real host. MCP `thread.search` with `scope`
//! `thread`, `subtree`, `project` and `all`, several hits per thread with neighbouring
//! messages, a time filter, and the `search_threads` frame's `subtree` scope.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, HostFrame, ModelSelection, ProjectId, ProjectText, RunId, ThreadId, ThreadKind,
    ThreadStatus,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult, ThreadSearchArgs, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::search::SearchIndex;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};

async fn open_host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    host.set_search(SearchIndex::open(dir.path()).unwrap());
    (host, dir)
}

/// A project of this host, named `key`, rooted in the test folder.
async fn project(host: &Host, dir: &tempfile::TempDir, key: &str) -> ProjectId {
    let root = dir.path().join(key);
    std::fs::create_dir_all(&root).unwrap();
    host.command(ClientFrame::CreateProject {
        req_id: format!("project-{key}"),
        client_request_id: format!("project-{key}"),
        title: ProjectText::parse(key).unwrap(),
        workspace_root: Some(ProjectText::parse(&root.display().to_string()).unwrap()),
        create_workspace_root_if_missing: Some(false),
        default_model_selection: None,
        scripts: None,
        machine: None,
    })
    .await
    .unwrap()
    .project_created
    .unwrap()
    .project
    .id
}

/// Start a thread (a worker under `parent` when given) whose first message is `text`. The fake
/// engine answers each message with "fake reply: <text>". Deeper lineage (a launch under a child,
/// a fork) is covered by goat2-host-search's `scope_tests`.
async fn start(
    host: &Host,
    key: &str,
    parent: Option<&ThreadId>,
    project: &ProjectId,
    text: &str,
) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("start-{key}"),
        client_request_id: format!("start-{key}"),
        kind: if parent.is_some() {
            ThreadKind::Worker
        } else {
            ThreadKind::User
        },
        title: Some(key.into()),
        bot_id: None,
        parent: parent.cloned(),
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        }),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some(text.into()),
        mode: None,
        workspace_strategy: None,
        project_id: Some(project.clone()),
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

/// Wait (bounded) until no thread runs or waits to start, then fill the index from the thread
/// folders. A queued start has no active run yet, so the status is read too: a follow-up sent while
/// a start still waits joins a person's adjacent follow-ups in one run instead of its own. A thread
/// that rests (idle, failed, or needing its person after a worker reported) is done.
async fn index_all(host: &Host, ids: &[&ThreadId]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let busy = ids.iter().any(|id| {
            WsHost::store(host).card(id).is_none_or(|card| {
                card.active_run_id.is_some()
                    || matches!(card.status, ThreadStatus::Queued | ThreadStatus::Running)
            })
        });
        if !busy {
            break;
        }
        // discipline-allow: test-wall-clock bounded poll for the fake engine's runs to end; no deadline is under test
        assert!(
            Instant::now() < deadline,
            "runs did not finish: {:?}",
            ids.iter()
                .map(|id| WsHost::store(host)
                    .card(id)
                    .map(|card| (card.status, card.active_run_id)))
                .collect::<Vec<_>>()
        );
        // discipline-allow: test-fixed-sleep polling interval of the bounded wait above, never a read-back after a sleep
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // This test's store is not wrapped for live indexing: fill the index from the folders.
    host.search_index()
        .unwrap()
        .rebuild(&*WsHost::store(host))
        .unwrap();
}

fn caller(thread: &ThreadId) -> Caller {
    Caller {
        thread_id: thread.clone(),
        run_id: RunId::new("search-run"),
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

async fn mcp(host: &Host, from: &ThreadId, args: Value) -> Value {
    let args: ThreadSearchArgs = serde_json::from_value(args).unwrap();
    match host.mcp().thread_search(&caller(from), args).await {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("thread.search failed: {other:?}"),
    }
}

async fn mcp_error(host: &Host, from: &ThreadId, args: Value) -> String {
    let args: ThreadSearchArgs = serde_json::from_value(args).unwrap();
    match host.mcp().thread_search(&caller(from), args).await {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("thread.search should fail: {other:?}"),
    }
}

fn hit_threads(page: &Value) -> Vec<String> {
    let mut ids: Vec<String> = page["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["threadId"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[tokio::test]
async fn thread_search_scopes_reach_the_thread_its_subtree_its_project_and_everything() {
    let (host, dir) = open_host().await;
    let pa = project(&host, &dir, "proj-a").await;
    let pb = project(&host, &dir, "proj-b").await;
    let root = start(&host, "root", None, &pa, "petrel plan for the root").await;
    let child = start(
        &host,
        "child",
        Some(&root),
        &pa,
        "petrel task for the child",
    )
    .await;
    let second = start(
        &host,
        "second",
        Some(&root),
        &pa,
        "petrel task for the second child",
    )
    .await;
    let sibling = start(&host, "sibling", None, &pa, "petrel note from a sibling").await;
    let elsewhere = start(&host, "elsewhere", None, &pb, "petrel note elsewhere").await;
    index_all(&host, &[&root, &child, &second, &sibling, &elsewhere]).await;

    let thread = mcp(&host, &root, json!({"query": "petrel", "scope": "thread"})).await;
    assert_eq!(thread["scope"], "thread", "{thread}");
    assert_eq!(thread["threadId"], root.as_str(), "{thread}");
    assert_eq!(hit_threads(&thread), vec![root.to_string()], "{thread}");

    let subtree = mcp(&host, &root, json!({"query": "petrel", "scope": "subtree"})).await;
    assert_eq!(subtree["scope"], "subtree", "{subtree}");
    assert_eq!(subtree["threadCount"], 3, "{subtree}");
    let mut family = vec![root.to_string(), child.to_string(), second.to_string()];
    family.sort();
    assert_eq!(hit_threads(&subtree), family, "{subtree}");

    // A child's subtree, named by threadId, leaves its parent, the other child and the sibling out.
    let lower = mcp(
        &host,
        &root,
        json!({"query": "petrel", "scope": "subtree", "threadId": child}),
    )
    .await;
    assert_eq!(hit_threads(&lower), vec![child.to_string()], "{lower}");

    let project = mcp(&host, &root, json!({"query": "petrel", "scope": "project"})).await;
    assert_eq!(project["scope"], "project", "{project}");
    assert_eq!(hit_threads(&project).len(), 4, "{project}");
    assert!(
        !hit_threads(&project).contains(&elsewhere.to_string()),
        "{project}"
    );

    let all = mcp(&host, &root, json!({"query": "petrel", "scope": "all"})).await;
    assert_eq!(all["scope"], "all_projects", "{all}");
    assert_eq!(hit_threads(&all).len(), 5, "{all}");

    // A date window before every message finds nothing; a window around today finds them.
    let old = mcp(
        &host,
        &root,
        json!({"query": "petrel", "scope": "all", "until": "2020-01-01"}),
    )
    .await;
    assert_eq!(old["total"], 0, "{old}");
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let recent = mcp(
        &host,
        &root,
        json!({"query": "petrel", "scope": "all", "since": today, "role": "user"}),
    )
    .await;
    // A person's messages only: one per thread, never the engine's echo.
    assert_eq!(recent["total"], 5, "{recent}");
    assert!(
        recent["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["source"] == "user"),
        "{recent}"
    );

    for bad in [
        json!({"query": "petrel", "scope": "thread", "projectId": pa}),
        json!({"query": "petrel", "scope": "all", "threadId": root}),
        json!({"query": "petrel", "threadId": root}),
        json!({"query": "petrel", "role": "tool"}),
        json!({"query": "petrel", "since": "last week"}),
        json!({"query": "petrel", "since": "2026-12-02", "until": "2026-12-01"}),
        json!({"query": "petrel", "scope": "thread", "hitsPerThread": 21}),
        json!({"query": "petrel", "scope": "thread", "context": 4}),
    ] {
        assert_eq!(
            mcp_error(&host, &root, bad.clone()).await,
            "invalid_params",
            "{bad}"
        );
    }
    assert_eq!(
        mcp_error(
            &host,
            &root,
            json!({"query": "petrel", "scope": "thread", "threadId": "no-such-thread"})
        )
        .await,
        "thread_not_found"
    );
}

#[tokio::test]
async fn a_thread_scope_returns_several_hits_with_their_neighbours() {
    let (host, dir) = open_host().await;
    let pa = project(&host, &dir, "proj-a").await;
    let id = start(&host, "talk", None, &pa, "first message about gannets").await;
    index_all(&host, &[&id]).await;
    for (n, text) in [
        "a filler message",
        "the gannet count is 42",
        "another filler",
    ]
    .into_iter()
    .enumerate()
    {
        let frame: ClientFrame = serde_json::from_value(json!({
            "type": "send_input", "reqId": format!("send-{n}"),
            "clientRequestId": format!("send-{n}"), "threadId": id, "text": text,
            "mode": "followup",
        }))
        .unwrap();
        host.command(frame).await.unwrap();
        index_all(&host, &[&id]).await;
    }
    let page = mcp(
        &host,
        &id,
        json!({"query": "gannet", "scope": "thread", "detail": "full"}),
    )
    .await;
    let hits = page["hits"].as_array().unwrap();
    // Both gannet messages and the fake engine's echo of each, newest message first.
    assert_eq!(hits.len(), 4, "{page}");
    assert_eq!(page["total"], 4, "{page}");
    let times: Vec<&str> = hits
        .iter()
        .map(|h| h["messageCreatedAt"].as_str().unwrap())
        .collect();
    let mut newest_first = times.clone();
    newest_first.sort_by(|a, b| b.cmp(a));
    assert_eq!(times, newest_first, "{page}");
    let mut snippets: Vec<&str> = hits
        .iter()
        .map(|h| h["snippet"].as_str().unwrap())
        .collect();
    snippets.sort();
    assert_eq!(
        snippets,
        // v1's snippet starts a little before the match: the echo's lead is cut with an ellipsis.
        vec![
            "fake reply: the gannet count is 42",
            "first message about gannets",
            "the gannet count is 42",
            "…first message about gannets",
        ],
        "{page}"
    );
    // Each hit carries its neighbours: the message just before and just after it in the thread.
    let count = hits
        .iter()
        .find(|h| h["snippet"] == "the gannet count is 42")
        .unwrap();
    let before = &count["context"]["before"][0];
    let after = &count["context"]["after"][0];
    assert!(
        before["createdAt"].as_str().unwrap() < count["messageCreatedAt"].as_str().unwrap(),
        "{page}"
    );
    assert!(
        after["createdAt"].as_str().unwrap() > count["messageCreatedAt"].as_str().unwrap(),
        "{page}"
    );
    assert!(
        ["user", "assistant"].contains(&before["role"].as_str().unwrap()),
        "{page}"
    );
    // The oldest message has nothing before it.
    let first = hits
        .iter()
        .find(|h| h["snippet"] == "first message about gannets")
        .unwrap();
    assert_eq!(first["context"]["before"], json!([]), "{page}");
    // A plain search keeps one hit per thread and no context.
    let plain = mcp(&host, &id, json!({"query": "gannet", "allProjects": true})).await;
    assert_eq!(plain["total"], 1, "{plain}");
    assert!(plain["hits"][0].get("context").is_none(), "{plain}");
    // One entry per thread in `threads`.
    assert_eq!(page["threads"].as_array().unwrap().len(), 1, "{page}");
}

#[tokio::test]
async fn the_search_threads_frame_takes_a_subtree_scope() {
    let (host, dir) = open_host().await;
    let pa = project(&host, &dir, "proj-a").await;
    let root = start(&host, "frame-root", None, &pa, "cormorant in the root").await;
    let child = start(
        &host,
        "frame-child",
        Some(&root),
        &pa,
        "cormorant in the child",
    )
    .await;
    let other = start(&host, "frame-other", None, &pa, "cormorant elsewhere").await;
    index_all(&host, &[&root, &child, &other]).await;
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "search_threads", "reqId": "r1", "clientRequestId": "k1", "query": "cormorant",
        "scope": "subtree", "threadId": root, "hitsPerThread": 3, "contextMessages": 1,
    }))
    .unwrap();
    let Ok(taken) = goat2_host::search::ws::take_frame(frame) else {
        panic!("not a search_threads frame");
    };
    let reply: HostFrame = goat2_host::search::ws::serve(&host, taken).await;
    let reply = serde_json::to_value(reply).unwrap();
    let matches = reply["value"]["searchThreads"]["matches"]
        .as_array()
        .unwrap();
    let mut ids: Vec<&str> = matches
        .iter()
        .map(|m| m["threadId"].as_str().unwrap())
        .collect();
    ids.sort();
    ids.dedup();
    let mut want = vec![root.as_str(), child.as_str()];
    want.sort();
    assert_eq!(ids, want, "{reply}");

    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "search_threads", "reqId": "r2", "clientRequestId": "k2", "query": "cormorant",
        "scope": "subtree",
    }))
    .unwrap();
    let Ok(taken) = goat2_host::search::ws::take_frame(frame) else {
        panic!("not a search_threads frame");
    };
    let refused = serde_json::to_value(goat2_host::search::ws::serve(&host, taken).await).unwrap();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "invalid_params", "{refused}");
}
