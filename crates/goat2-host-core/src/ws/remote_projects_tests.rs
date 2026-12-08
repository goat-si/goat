//! The owner half of a remote `subscribe_projects` (ui_remote_panels.projects/1): one snapshot of this host's
//! projects, with this host's secrets redacted from every string that can hold one, and never a second hop.
use super::*;
use std::sync::Arc;
use std::time::Duration;

use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

const SECRET: &str = "ownerOnlyApprovalCanary7741";

async fn open_host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    (host, dir)
}

fn subscribe(machine: Option<serde_json::Value>) -> Box<ClientFrame> {
    let mut frame = serde_json::json!({"type": "subscribe_projects", "subId": "p"});
    if let Some(machine) = machine {
        frame["machine"] = machine;
    }
    Box::new(serde_json::from_value(frame).unwrap())
}

#[tokio::test]
async fn the_owner_answers_its_projects_with_its_secrets_redacted() {
    let (host, dir) = open_host().await;
    let _guard = host.register_approval_value(SECRET).unwrap();
    let root = dir.path().join(format!("app-{SECRET}"));
    let create: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "create_project", "reqId": "r", "clientRequestId": "c", "title": "app",
        "workspaceRoot": root.to_string_lossy(), "createWorkspaceRootIfMissing": true,
        "scripts": [{"id": "dev", "name": format!("dev {SECRET}"), "command": format!("TOKEN={SECRET} pnpm dev"),
            "icon": "play", "runOnWorktreeCreate": false}]
    }))
    .unwrap();
    WsHost::command(&host, create)
        .await
        .expect("project created");

    let value = execute_peer_projects_frame(&host, subscribe(None), "peer-a")
        .await
        .expect("snapshot");
    let text = value.to_string();
    assert!(!text.contains(SECRET), "a secret crossed Pen 2: {text}");
    let project = &value["projects"][0];
    assert_eq!(project["title"], "app", "{value}");
    let script = &project["scripts"][0];
    assert_eq!(script["id"], "dev", "{value}");
    assert!(
        script["command"].as_str().unwrap().contains("[REDACTED]"),
        "{value}"
    );
    assert!(
        script["command"].as_str().unwrap().ends_with("pnpm dev"),
        "{value}"
    );
    assert!(
        project["workspaceRoot"]
            .as_str()
            .unwrap()
            .contains("[REDACTED]"),
        "{value}"
    );
    // The snapshot is the same list the local feed sends: the owner's own projects, unchanged.
    let local = host.watch_projects().unwrap().borrow().clone();
    assert_eq!(value["projects"].as_array().unwrap().len(), local.len());
    assert_eq!(project["id"], serde_json::json!(local[0].id));
}

#[tokio::test]
async fn the_owner_refuses_a_projects_feed_that_names_a_machine() {
    let (host, _dir) = open_host().await;
    let err = execute_peer_projects_frame(
        &host,
        subscribe(Some(serde_json::json!({"nodeId": "peer-c", "name": "C"}))),
        "peer-a",
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
}
