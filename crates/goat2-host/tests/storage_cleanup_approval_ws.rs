#![cfg(any(target_os = "linux", target_os = "macos"))]

use futures_util::{SinkExt, StreamExt};
use goat2_host::{
    core::{Host, HostOptions},
    engine::fake::{FakeEngine, FakeScript},
    stall::StallRecorder,
    store::LaneAStore,
};
use goat2_host_testkit as _;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::{path::Path, sync::Arc, time::Duration};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

async fn receive(ws: &mut Socket, predicate: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
                let value: Value = serde_json::from_str(&text).unwrap();
                if predicate(&value) {
                    return value;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for WebSocket frame")
}
async fn send(ws: &mut Socket, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}
async fn command(ws: &mut Socket, mut frame: Value, key: &str) -> Value {
    frame["reqId"] = json!(key);
    frame["clientRequestId"] = json!(key);
    send(ws, frame).await;
    receive(ws, |v| v["reqId"] == key).await
}
fn git(root: &Path, args: &[&str]) -> String {
    let output = goat2_host_testkit::git()
        .current_dir(root)
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[tokio::test]
async fn approved_worktree_cleanup_over_authenticated_websocket() {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let repo = root.join("repo");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked"), "fixture\n").unwrap();
    git(&repo, &["add", "tracked"]);
    git(&repo, &["commit", "-q", "-m", "fixture"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let (store, _) = LaneAStore::open(&data).unwrap();
    let mut opts = HostOptions::new(
        data.clone(),
        1,
        "ui-token".into(),
        repo.display().to_string(),
    );
    opts.storage_cleanup_approval_enabled = true;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    assert!(
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .is_err()
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    send(
        &mut ws,
        json!({"type":"subscribe_host_status","subId":"status"}),
    )
    .await;
    let status = receive(&mut ws, |v| v["type"] == "host_status").await;
    assert_eq!(status["storageCleanupApproval"], true, "{status}");
    let project = command(
        &mut ws,
        json!({"type":"create_project","title":"Fixture","workspaceRoot":repo}),
        "project",
    )
    .await;
    assert_eq!(project["ok"], true, "{project}");
    let project_id = project["value"]["projectCreated"]["id"]
        .as_str()
        .expect("project id")
        .to_owned();
    let neighbor = command(&mut ws, json!({"type":"start_thread","kind":"user","title":"neighbor","projectId":project_id,"cwd":repo,"text":"neighbor", "modelSelection":{"instanceId":"codex","model":"test-model"},"workspaceStrategy":{"type":"worktree","baseRef":"main","startFromOrigin":false}}), "neighbor").await;
    assert_eq!(neighbor["ok"], true, "{neighbor}");
    let neighbor_id = neighbor["value"]["threadId"].as_str().unwrap();
    let neighbor_tid = goat2_contracts::ThreadId::new(neighbor_id);
    let neighbor_path = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Some(workspace) = host.store().card(&neighbor_tid).and_then(|c| c.workspace)
                && workspace.preparation == Some(goat2_contracts::WorktreePreparation::Ready)
                && let Some(path) = workspace.worktree_path
                && host.busy_threads() == 0
            {
                break std::path::PathBuf::from(path);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("neighbor worktree creation");
    let neighbor_thread = data.join("threads").join(neighbor_id).join("goat.jsonl");
    let neighbor_before = std::fs::read(&neighbor_thread).unwrap();
    let started = command(&mut ws, json!({"type":"start_thread","kind":"user","title":"cleanup","projectId":project_id,"cwd":repo,"text":"fixture", "modelSelection":{"instanceId":"codex","model":"test-model"},"workspaceStrategy":{"type":"worktree","baseRef":"main","startFromOrigin":false}}), "start").await;
    assert_eq!(started["ok"], true, "{started}");
    let id = started["value"]["threadId"]
        .as_str()
        .expect("thread id")
        .to_owned();
    let tid = goat2_contracts::ThreadId::new(&id);
    let path = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Some(card) = host.store().card(&tid) {
                if let Some(workspace) = card.workspace {
                    if workspace.preparation != Some(goat2_contracts::WorktreePreparation::Ready) {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                    if let Some(path) = workspace.worktree_path {
                        let path = std::path::PathBuf::from(path.to_string());
                        if path.join("tracked").exists() && host.busy_threads() == 0 {
                            break path;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("worktree creation");
    let archived = command(
        &mut ws,
        json!({"type":"archive_thread","threadId":id,"archived":true}),
        "archive",
    )
    .await;
    assert_eq!(archived["ok"], true, "{archived}");
    let candidates = command(
        &mut ws,
        json!({"type":"storage_cleanup_candidates"}),
        "candidates",
    )
    .await;
    assert_eq!(candidates["ok"], true, "{candidates}");
    let row = candidates["value"]["storageCleanupCandidates"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["threadId"] == id)
        .expect("owned candidate");
    assert_eq!(row["eligible"], true, "{row}");
    let item = row["itemId"].as_str().unwrap();
    let approval = command(
        &mut ws,
        json!({"type":"storage_cleanup_request","itemIds":[item]}),
        "request",
    )
    .await;
    assert_eq!(approval["ok"], true, "{approval}");
    let a = &approval["value"]["storageCleanupApproval"];
    assert_eq!(a["status"], "needs_human", "{approval}");
    let token = a["approvalToken"].as_str().unwrap();
    let request_id = a["requestId"].as_str().unwrap();
    let pending = command(
        &mut ws,
        json!({"type":"storage_cleanup_execute","approvalToken":token}),
        "pending",
    )
    .await;
    assert_eq!(pending["ok"], false, "{pending}");
    assert!(path.exists());
    send(&mut ws, json!({"type":"subscribe_inbox","subId":"inbox"})).await;
    let inbox = receive(&mut ws, |v| {
        v["type"] == "inbox" && v.to_string().contains(request_id)
    })
    .await;
    assert!(inbox.to_string().contains(request_id));
    let resolved = command(
        &mut ws,
        json!({"type":"resolve_request","threadId":id,"requestId":request_id,"outcome":"accept"}),
        "resolve",
    )
    .await;
    assert_eq!(resolved["ok"], true, "{resolved}");
    let execute = command(
        &mut ws,
        json!({"type":"storage_cleanup_execute","approvalToken":token}),
        "execute",
    )
    .await;
    assert_eq!(execute["ok"], true, "{execute}");
    assert_eq!(
        execute["value"]["storageCleanupExecution"]["items"][0]["outcome"], "deleted",
        "{execute}"
    );
    assert!(!path.exists());
    let status = command(
        &mut ws,
        json!({"type":"get_thread_workspace_status","threadId":id}),
        "workspace-status",
    )
    .await;
    assert_eq!(status["ok"], true, "{status}");
    let workspace_status = &status["value"]["threadWorkspaceStatus"];
    assert_eq!(workspace_status["state"], "cleaned", "{status}");
    assert_eq!(workspace_status["recreatable"], true, "{status}");
    assert_eq!(workspace_status["snapshot"]["headSha"], head, "{status}");
    assert!(
        workspace_status["snapshot"]["snapshotRef"]
            .as_str()
            .unwrap()
            .starts_with("refs/goat/snapshots/"),
        "{status}"
    );
    let replay = command(
        &mut ws,
        json!({"type":"storage_cleanup_execute","approvalToken":token}),
        "replay",
    )
    .await;
    assert_eq!(
        replay["value"]["storageCleanupExecution"], execute["value"]["storageCleanupExecution"],
        "{replay}"
    );
    assert!(!path.exists());
    assert_eq!(
        std::fs::read_to_string(repo.join("tracked")).unwrap(),
        "fixture\n"
    );
    assert_eq!(
        std::fs::read_to_string(neighbor_path.join("tracked")).unwrap(),
        "fixture\n"
    );
    assert_eq!(std::fs::read(neighbor_thread).unwrap(), neighbor_before);
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn cleanup_is_off_by_default_for_authenticated_ui() {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let data = dir.path().canonicalize().unwrap().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let opts = HostOptions::new(
        data.clone(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    send(
        &mut ws,
        json!({"type":"subscribe_host_status","subId":"status"}),
    )
    .await;
    let status = receive(&mut ws, |v| v["type"] == "host_status").await;
    assert_ne!(status["storageCleanupApproval"], true, "{status}");
    let candidates = command(
        &mut ws,
        json!({"type":"storage_cleanup_candidates"}),
        "candidates",
    )
    .await;
    assert_eq!(candidates["ok"], true, "{candidates}");
    for (key, frame) in [
        (
            "request",
            json!({"type":"storage_cleanup_request","itemIds":["unknown"]}),
        ),
        (
            "execute",
            json!({"type":"storage_cleanup_execute","approvalToken":"unknown"}),
        ),
    ] {
        let reply = command(&mut ws, frame, key).await;
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"]["reason"], "not_available", "{reply}");
    }
    server.abort();
    host.shutdown().await;
}
