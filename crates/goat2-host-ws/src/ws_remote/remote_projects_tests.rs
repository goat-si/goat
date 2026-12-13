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

/// Lane RP (moved from `goat2-host-core/src/mcp/remote_dispatch_security_tests.rs`, P16-1 C1.3):
/// a full peer's Add project runs on this host: browse lists this host's folders, and open/create
/// make this host's project, under a request key bound to the Pen-proved sender.
#[tokio::test]
async fn ui_projects_browse_open_and_create_run_here_for_a_full_peer() {
    use goat2_host_core::mcp::remote_dispatch::handle_peer_rpc_with_access;
    use goat2_host_peer::access::PeerAccess;
    use goat2_host_peer::peer::Peer;
    use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest, PeerRpcResponse};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        )
        .with_ws_remote(Arc::new(crate::WsRemoteDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let full_peer = Peer {
        node_id: "full-peer".into(),
        name: "full-peer".into(),
    };
    let access = PeerAccess::new("self-host");
    access.set_members(["self-host", "full-peer"].map(str::to_owned).into());

    let existing = dir.path().join("existing-app");
    std::fs::create_dir(&existing).unwrap();
    let run = |frame: serde_json::Value| {
        let req = PeerRpcRequest::new(
            "req",
            PeerRpcBody::UiProjects {
                frame: Box::new(serde_json::from_value(frame).unwrap()),
            },
        );
        handle_peer_rpc_with_access(&host, &full_peer, req, Some(&access))
    };
    let ok = |resp: PeerRpcResponse| -> serde_json::Value {
        assert!(resp.ok, "{resp:?}");
        let value = resp.value.expect("value");
        value
            .get("Ok")
            .cloned()
            .unwrap_or_else(|| panic!("{value}"))
    };

    let browse = ok(run(serde_json::json!({
        "type": "browse_directory", "reqId": "b", "clientRequestId": "b",
        "partialPath": format!("{}/", dir.path().display())
    }))
    .await);
    let names: Vec<&str> = browse["directoryBrowse"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert!(names.contains(&"existing-app"), "{browse}");

    let open = serde_json::json!({
        "type": "open_project_folder", "reqId": "o", "clientRequestId": "open-1",
        "workspaceRoot": existing.to_string_lossy()
    });
    let opened = ok(run(open.clone()).await);
    assert_eq!(opened["projectOpened"]["created"], true, "{opened}");
    let id = opened["projectOpened"]["project"]["id"].clone();
    let again = ok(run(open).await);
    assert_eq!(again["projectOpened"]["project"]["id"], id);

    let fresh = dir.path().join("fresh-app");
    let created = ok(run(serde_json::json!({
        "type": "create_project", "reqId": "c", "clientRequestId": "create-1",
        "title": "fresh-app", "workspaceRoot": fresh.to_string_lossy(),
        "createWorkspaceRootIfMissing": true
    }))
    .await);
    assert_eq!(created["projectCreated"]["title"], "fresh-app", "{created}");
    assert!(fresh.is_dir());
    assert_eq!(host.watch_projects().unwrap().borrow().len(), 2);

    let wire = |frame: serde_json::Value| {
        serde_json::from_value::<PeerRpcRequest>(serde_json::json!({
            "reqId": "r",
            "body": {"op": "ui_projects", "frame": frame}
        }))
    };
    let browse = serde_json::json!({
        "type": "browse_directory", "reqId": "b", "clientRequestId": "b", "partialPath": "~/"
    });
    assert!(wire(browse.clone()).is_ok());
    let mut two_hop = browse;
    two_hop["machine"] = serde_json::json!({"nodeId": "elsewhere", "name": "elsewhere"});
    assert!(wire(two_hop).is_err());

    host.shutdown().await;
}
