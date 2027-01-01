//! The owner half of a remote `subscribe_projects` (ui_remote_panels.projects/1): one snapshot of this host's
//! projects, with this host's secrets redacted from every string that can hold one, and never a second hop.
use super::*;
use std::sync::Arc;
use std::time::Duration;

use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_host_core::core::HostOptions;

const SECRET: &str = "ownerOnlyApprovalCanary7741";

async fn open_host() -> (Host, tempfile::TempDir) {
    // The own temp folder of a Mac user is in /private/var, where the host makes no project.
    let temp = if cfg!(unix) {
        "/tmp".into()
    } else {
        std::env::temp_dir()
    };
    let dir = tempfile::tempdir_in(temp).unwrap();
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

fn new_folder(parent: &std::path::Path, key: &str, name: &str) -> Box<ClientFrame> {
    Box::new(
        serde_json::from_value(serde_json::json!({
            "type": "create_directory", "reqId": "r", "clientRequestId": key,
            "parentPath": parent.to_string_lossy(), "name": name
        }))
        .unwrap(),
    )
}

/// Add project's New folder from another machine: made here as this host's own command, its key bound
/// to the Pen-proved sender (a repeat from that peer replays, the same key from another peer is its own
/// request), never inside this host's data folder, never a second hop.
#[tokio::test]
async fn a_peer_makes_a_new_folder_here_with_its_key_bound_to_that_peer() {
    let (host, data) = open_host().await;
    let browse = tempfile::tempdir().unwrap();
    let parent = std::fs::canonicalize(browse.path()).unwrap();
    let made = execute_peer_projects_frame(&host, new_folder(&parent, "k", "app"), "peer-a")
        .await
        .expect("made");
    assert_eq!(made["directoryCreated"]["name"], "app", "{made}");
    assert!(parent.join("app").is_dir());
    let again = execute_peer_projects_frame(&host, new_folder(&parent, "k", "app"), "peer-a")
        .await
        .expect("the first answer again");
    assert_eq!(
        again["directoryCreated"]["fullPath"], made["directoryCreated"]["fullPath"],
        "{again}"
    );
    execute_peer_projects_frame(&host, new_folder(&parent, "k", "other"), "peer-b")
        .await
        .expect("another peer's own request");
    assert!(parent.join("other").is_dir());
    let conflict = execute_peer_projects_frame(&host, new_folder(&parent, "k", "third"), "peer-a")
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict", "{conflict:?}");
    assert!(!parent.join("third").exists());
    let inside_data =
        execute_peer_projects_frame(&host, new_folder(data.path(), "k2", "x"), "peer-a")
            .await
            .unwrap_err();
    assert_eq!(inside_data.reason, "protected_location", "{inside_data:?}");
    assert!(!data.path().join("x").exists());
    let mut hop = serde_json::to_value(&*new_folder(&parent, "k3", "hop")).unwrap();
    hop["machine"] = serde_json::json!({"nodeId": "peer-c", "name": "peer-c"});
    let refused = execute_peer_projects_frame(
        &host,
        Box::new(serde_json::from_value(hop).unwrap()),
        "peer-a",
    )
    .await
    .unwrap_err();
    assert_eq!(refused.reason, "invalid_request", "{refused:?}");
    assert!(!parent.join("hop").exists());
}
