//! Two-host integration tests for Settings > Memory on another machine over Pen 2
//! (`ui_remote_settings.memory/1`, `PeerRpcBody::UiSettings`): Mac A's window reads Mac B's memory
//! status, writes and reads Mac B's memory files, and the file lands in Mac B's store only. Memory
//! needs thread-control trust; workers, voters, phones and older peers are refused.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::api::WsHost;
use goat2_host::ws::peer::{PeerCapability, PeerRole};
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

const NOTE: &str = "- Written on Mac B from Mac A's window (remote memory canary 7731).";

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

async fn read_local(host: &goat2_host::core::Host, path: &str) -> Value {
    let reply = WsHost::command(
        host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "memory_read_file", "reqId": "own", "clientRequestId": format!("own-{path}"), "path": path
        }))
        .unwrap(),
    )
    .await;
    match reply {
        Ok(value) => serde_json::to_value(value).unwrap(),
        Err(error) => json!({ "error": error.reason }),
    }
}

#[tokio::test]
async fn host_status_advertises_remote_memory() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let frame = read_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs"
    })
    .await;
    assert_eq!(frame["remoteMemory"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn memory_is_read_and_written_on_the_target_only() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    // Mac B's memory status, forwarded as a live subscription.
    send_json(
        &mut ws,
        json!({"type": "subscribe_memory", "subId": "mem-b", "machine": remote_machine()}),
    )
    .await;
    let status = read_until(&mut ws, |v| {
        v["type"] == "memory_status" && v["subId"] == "mem-b"
    })
    .await;
    assert!(status["status"].is_object(), "{status}");
    let files_before = status["status"]["fileCount"].as_u64().expect("fileCount");

    let content = format!("# Memory\n\n{NOTE}\n");
    let written = command(
        &mut ws,
        "w-1",
        json!({"type": "memory_write_file", "clientRequestId": "w-k1",
        "path": "MEMORY.md", "content": content, "machine": remote_machine()}),
    )
    .await;
    assert_eq!(written["ok"], true, "{written}");
    let read = command(
        &mut ws,
        "r-1",
        json!({"type": "memory_read_file", "clientRequestId": "r-k1",
        "path": "MEMORY.md", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(read["ok"], true, "{read}");
    assert!(
        read.to_string().contains("remote memory canary 7731"),
        "{read}"
    );
    let listed = command(
        &mut ws,
        "l-1",
        json!({"type": "memory_list_files", "clientRequestId": "l-k1",
        "machine": remote_machine()}),
    )
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    // A new page written from here shows up in Mac B's live status on this window.
    let page = command(
        &mut ws,
        "w-page",
        json!({"type": "memory_write_file", "clientRequestId": "w-page-k",
        "path": "concepts/remote-canary.md", "content": format!("# Remote canary\n\n{NOTE}\n"),
        "machine": remote_machine()}),
    )
    .await;
    assert_eq!(page["ok"], true, "{page}");
    let updated = read_until(&mut ws, |v| {
        v["type"] == "memory_status"
            && v["subId"] == "mem-b"
            && v["status"]["fileCount"].as_u64() > Some(files_before)
    })
    .await;
    assert!(updated["status"].is_object(), "{updated}");
    // A retry of the same write (same request key from this machine) replays its answer.
    let replay = command(
        &mut ws,
        "w-page-retry",
        json!({"type": "memory_write_file", "clientRequestId": "w-page-k",
        "path": "concepts/remote-canary.md", "content": format!("# Remote canary\n\n{NOTE}\n"),
        "machine": remote_machine()}),
    )
    .await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(replay["value"]["deduped"], true, "{replay}");
    assert_eq!(
        replay["value"]["memoryEdit"], page["value"]["memoryEdit"],
        "{replay}"
    );

    // Mac B's own store has it; Mac A's does not.
    assert!(
        read_local(&mesh.b.host, "MEMORY.md")
            .await
            .to_string()
            .contains("remote memory canary 7731")
    );
    assert!(
        !read_local(&mesh.a.host, "MEMORY.md")
            .await
            .to_string()
            .contains("remote memory canary 7731")
    );
    assert!(
        !read_local(&mesh.a.host, "concepts/remote-canary.md")
            .await
            .to_string()
            .contains("remote memory canary 7731")
    );

    // Without thread control on Mac B every memory frame is refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    send_json(
        &mut ws,
        json!({"type": "subscribe_memory", "subId": "mem-denied", "machine": remote_machine()}),
    )
    .await;
    let denied = read_until(&mut ws, |v| {
        v["subId"] == "mem-denied" && (v["type"] == "error" || v["type"] == "memory_status")
    })
    .await;
    assert_eq!(
        denied["type"], "error",
        "status feed without thread control: {denied}"
    );
    for (req, frame) in [
        (
            "r-2",
            json!({"type": "memory_read_file", "clientRequestId": "r-k2", "path": "MEMORY.md", "machine": remote_machine()}),
        ),
        (
            "w-2",
            json!({"type": "memory_write_file", "clientRequestId": "w-k2", "path": "MEMORY.md", "content": "# Memory\n", "machine": remote_machine()}),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
    }
    assert!(
        read_local(&mesh.b.host, "MEMORY.md")
            .await
            .to_string()
            .contains("remote memory canary 7731")
    );
    mesh.close().await;
}

/// A page on Mac B (edited there by hand) that holds a value kept from other machines reads there with the value hidden;
/// saving that view from Mac A would write the mark over the value, so Mac B refuses it.
#[tokio::test]
async fn a_page_with_a_hidden_value_is_not_overwritten_from_another_machine() {
    let mesh = Mesh::new().await;
    let seeded = "# Staging\n\nThe staging key is AKIAHUNTER2STAGING77\n";
    // Edited on Mac B itself, outside GOAT (the memory folder is plain files there).
    let page = mesh
        .b
        .data_dir()
        .join("memory")
        .join("concepts")
        .join("staging.md");
    std::fs::create_dir_all(page.parent().unwrap()).unwrap();
    std::fs::write(&page, seeded).unwrap();
    let mut ws = mesh.connect().await;
    let read = command(
        &mut ws,
        "r-hidden",
        json!({"type": "memory_read_file", "clientRequestId": "r-hidden-k",
        "path": "concepts/staging.md", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(read["ok"], true, "{read}");
    let shown = read["value"]["memoryFile"]["content"]
        .as_str()
        .expect("content");
    assert!(!shown.contains("AKIAHUNTER2STAGING77"), "{read}");
    let edited = format!("{shown}\nOne more line from Mac A.\n");
    let saved = command(
        &mut ws,
        "w-hidden",
        json!({"type": "memory_write_file", "clientRequestId": "w-hidden-k",
        "path": "concepts/staging.md", "content": edited,
        "baseRevision": read["value"]["memoryFile"]["revision"], "machine": remote_machine()}),
    )
    .await;
    assert_eq!(saved["ok"], false, "{saved}");
    assert_eq!(saved["error"]["reason"], "not_allowed", "{saved}");
    assert!(
        read_local(&mesh.b.host, "concepts/staging.md")
            .await
            .to_string()
            .contains("AKIAHUNTER2STAGING77"),
        "the hidden value stays on Mac B"
    );
    mesh.close().await;
}

/// Settings trust is needed too: a peer that may control threads but not manage settings on
/// Mac B gets nothing from its memory.
#[tokio::test]
async fn memory_without_settings_trust_is_refused() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ManageSettings);
    let res = command(
        &mut ws,
        "l-ms",
        json!({"type": "memory_list_files", "clientRequestId": "l-k-ms", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    let res = command(
        &mut ws,
        "w-ms",
        json!({"type": "memory_write_file", "clientRequestId": "w-k-ms", "path": "MEMORY.md",
        "content": format!("# Memory\n\n{NOTE}\n"), "machine": remote_machine()}),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert!(
        !read_local(&mesh.b.host, "MEMORY.md")
            .await
            .to_string()
            .contains("remote memory canary 7731")
    );
    mesh.close().await;
}

#[tokio::test]
async fn memory_denies_worker_voter_and_phone_peers() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        let res = command(
            &mut ws,
            &format!("l-{label}"),
            json!({"type": "memory_list_files",
            "clientRequestId": format!("l-k-{label}"), "machine": remote_machine()}),
        )
        .await;
        assert_eq!(res["ok"], false, "{label} must be denied: {res}");
    }
    for raw in [
        json!({"type": "subscribe_memory", "subId": "s", "machine": remote_machine()}),
        json!({"type": "memory_list_files", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "memory_write_file", "reqId": "r", "clientRequestId": "c", "path": "MEMORY.md", "content": "x", "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that does not advertise Memory answers `remote_outdated` before the request leaves.
#[tokio::test]
async fn memory_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let res = command(
        &mut ws,
        "old",
        json!({"type": "memory_write_file", "clientRequestId": "k1",
        "path": "MEMORY.md", "content": "# Memory\n", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    a.host.shutdown().await;
    server.abort();
}
