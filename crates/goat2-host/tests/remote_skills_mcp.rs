//! Two-host integration tests for Settings > Skills & MCP on another machine over Pen 2
//! (`ui_remote_settings.skills_mcp/1`, `PeerRpcBody::UiSettings`): global skills and MCP
//! servers change on the target only, secret values never leave the home host, and workers,
//! voters, phones and older peers are refused.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;

use goat2_contracts::{ClientFrame, HostSettings, McpServerConfig};
use goat2_host::api::WsHost;
use goat2_host::ws::peer::PeerRole;
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

const HOME_TYPED_ENV: &str = "homeTypedEnvSecret-5544332211";
const HOME_TYPED_HEADER: &str = "Bearer homeTypedHeader-9988776655";

/// True when any file under `dir` holds `needle` (settings, secret stores, logs, the event store).
fn tree_contains(dir: &std::path::Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => tree_contains(&path, needle),
            Ok(t) if t.is_file() => std::fs::read(&path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
                .unwrap_or(false),
            _ => false,
        }
    })
}

fn settings_of(host: &goat2_host::core::Host) -> HostSettings {
    WsHost::watch_settings(host).unwrap().borrow().clone()
}

fn write_skill(data_dir: &std::path::Path, folder: &str) {
    let dir = data_dir.join("skills").join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {folder}\ndescription: {folder} skill\n---\nbody"),
    )
    .unwrap();
}

fn skill_names(result: &Value) -> Vec<String> {
    result["value"]["globalSkills"]["skills"]
        .as_array()
        .unwrap_or_else(|| panic!("no inventory: {result}"))
        .iter()
        .filter_map(|s| s["name"].as_str().map(str::to_owned))
        .collect()
}

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

#[tokio::test]
async fn host_status_advertises_remote_skills_mcp() {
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
    // Clients send Skills & MCP for another machine only to a host that says it forwards them.
    assert_eq!(frame["remoteSkillsMcp"], true, "{frame}");
    assert_eq!(frame["remoteMcpEdit"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_global_skills_list_and_remove_on_the_target_only() {
    let mesh = Mesh::new().await;
    write_skill(mesh.a.data_dir(), "home-only");
    write_skill(mesh.b.data_dir(), "target-only");
    let mut ws = mesh.connect().await;

    let listed = command(
        &mut ws,
        "scan-1",
        json!({"type": "rescan_global_skills", "clientRequestId": "scan-k1", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    let names = skill_names(&listed);
    assert!(names.iter().any(|n| n.contains("target-only")), "{listed}");
    assert!(!names.iter().any(|n| n.contains("home-only")), "{listed}");

    let removed = command(
        &mut ws,
        "rm-1",
        json!({"type": "remove_global_skill", "clientRequestId": "rm-k1", "name": "goat:target-only", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(
        !skill_names(&removed)
            .iter()
            .any(|n| n.contains("target-only")),
        "{removed}"
    );
    assert!(!mesh.b.data_dir().join("skills/target-only").exists());
    assert!(
        mesh.a.data_dir().join("skills/home-only").exists(),
        "home skills stay"
    );

    // The same request key again: the target's dedupe answers what it already did.
    let again = command(
        &mut ws,
        "rm-2",
        json!({"type": "remove_global_skill", "clientRequestId": "rm-k1", "name": "goat:target-only", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(again["ok"], true, "{again}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_mcp_servers_are_added_changed_and_toggled_on_the_target_only() {
    let mesh = Mesh::new().await;
    // A server with a stored header secret, made on the target itself.
    WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "upsert_mcp_server", "reqId": "seed", "clientRequestId": "seed",
            "name": "linear",
            "server": {"transport": "http", "url": "https://mcp.linear.app/sse",
                "headers": {"Authorization": {"kind": "value", "value": "Bearer target-secret-1234"}}}
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let mut ws = mesh.connect().await;

    // A whole server, typed in the home window, is added and changed on the target: the command,
    // arguments, URL and secret values go there once and are stored only there.
    let added = command(
        &mut ws,
        "add-1",
        json!({"type": "upsert_mcp_server", "clientRequestId": "add-k1", "name": "files",
            "server": {"transport": "stdio", "command": "/usr/local/bin/files-mcp", "args": ["--root", "/srv"],
                "env": {"FILES_TOKEN": {"kind": "value", "value": HOME_TYPED_ENV}}},
            "machine": remote_machine()}),
    )
    .await;
    assert_eq!(added["ok"], true, "{added}");
    assert_eq!(
        added["value"]["mcpServer"]["env"]["FILES_TOKEN"]["hasValue"], true,
        "{added}"
    );
    let changed = command(
        &mut ws,
        "val-1",
        json!({"type": "upsert_mcp_server", "clientRequestId": "val-k1", "name": "linear",
            "server": {"transport": "http", "url": "https://mcp.linear.app/sse",
                "headers": {"Authorization": {"kind": "value", "value": HOME_TYPED_HEADER}}},
            "machine": remote_machine()}),
    )
    .await;
    assert_eq!(changed["ok"], true, "{changed}");
    for reply in [&added, &changed] {
        let text = reply.to_string();
        assert!(
            !text.contains(HOME_TYPED_ENV) && !text.contains(HOME_TYPED_HEADER),
            "echoed: {text}"
        );
        assert!(!text.contains("target-secret-1234"), "echoed: {text}");
    }
    match settings_of(&mesh.b.host).mcp_servers.get("files") {
        Some(McpServerConfig::Stdio {
            command, args, env, ..
        }) => {
            assert_eq!(command, "/usr/local/bin/files-mcp");
            assert_eq!(args, &vec!["--root".to_owned(), "/srv".to_owned()]);
            assert!(env["FILES_TOKEN"].has_value, "stored on the target");
        }
        other => panic!("files: {other:?}"),
    }
    assert!(
        tree_contains(mesh.b.data_dir(), HOME_TYPED_ENV),
        "the target keeps the typed value"
    );
    assert!(
        tree_contains(mesh.b.data_dir(), HOME_TYPED_HEADER),
        "the target keeps the typed value"
    );
    assert!(
        settings_of(&mesh.a.host).mcp_servers.is_empty(),
        "home unchanged"
    );
    for secret in [HOME_TYPED_ENV, HOME_TYPED_HEADER, "target-secret-1234"] {
        assert!(
            !tree_contains(mesh.a.data_dir(), secret),
            "home store or logs hold a secret"
        );
    }
    let removed_files = command(
        &mut ws,
        "rm-files",
        json!({"type": "remove_mcp_server", "clientRequestId": "rm-files-k", "name": "files", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(removed_files["ok"], true, "{removed_files}");
    assert_eq!(
        settings_of(&mesh.b.host)
            .mcp_servers
            .keys()
            .collect::<Vec<_>>(),
        vec!["linear"]
    );

    // On and off, and dropping a key, run on the target; nothing but the name crosses.
    let off = command(
        &mut ws,
        "off-1",
        json!({"type": "patch_mcp_server", "clientRequestId": "off-k1", "name": "linear",
            "enabled": false, "machine": remote_machine()}),
    )
    .await;
    assert_eq!(off["ok"], true, "{off}");
    match settings_of(&mesh.b.host).mcp_servers.get("linear") {
        Some(McpServerConfig::Http {
            enabled, headers, ..
        }) => {
            assert!(!enabled);
            assert!(headers["Authorization"].has_value, "the secret is kept");
        }
        other => panic!("linear: {other:?}"),
    }
    let dropped = command(
        &mut ws,
        "drop-1",
        json!({"type": "patch_mcp_server", "clientRequestId": "drop-k1", "name": "linear",
            "removeKeys": ["Authorization"], "machine": remote_machine()}),
    )
    .await;
    assert_eq!(dropped["ok"], true, "{dropped}");
    assert!(
        matches!(settings_of(&mesh.b.host).mcp_servers.get("linear"),
            Some(McpServerConfig::Http { enabled: false, headers, .. }) if headers.is_empty()),
        "key dropped, still off"
    );
    assert!(
        settings_of(&mesh.a.host).mcp_servers.is_empty(),
        "home unchanged"
    );

    let removed = command(
        &mut ws,
        "rm-1",
        json!({"type": "remove_mcp_server", "clientRequestId": "rm-k1", "name": "linear", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(removed["ok"], true, "{removed}");
    assert!(settings_of(&mesh.b.host).mcp_servers.is_empty());
    mesh.close().await;
}

#[tokio::test]
async fn remote_skills_mcp_denies_worker_voter_and_phone_peers() {
    let mesh = Mesh::new().await;
    write_skill(mesh.b.data_dir(), "kept");
    WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "upsert_mcp_server", "reqId": "seed", "clientRequestId": "seed", "name": "x",
            "server": {"transport": "stdio", "command": "/bin/x"}
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let mut ws = mesh.connect().await;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        for (kind, frame) in [
            (
                "scan",
                json!({"type": "rescan_global_skills", "clientRequestId": format!("s-{label}"), "machine": remote_machine()}),
            ),
            (
                "rm",
                json!({"type": "remove_global_skill", "clientRequestId": format!("r-{label}"), "name": "goat:kept", "machine": remote_machine()}),
            ),
            (
                "off",
                json!({"type": "patch_mcp_server", "clientRequestId": format!("a-{label}"), "name": "x",
                "enabled": false, "machine": remote_machine()}),
            ),
            (
                "upsert",
                json!({"type": "upsert_mcp_server", "clientRequestId": format!("u-{label}"), "name": "x",
                "server": {"transport": "stdio", "command": "/bin/other"}, "machine": remote_machine()}),
            ),
        ] {
            let res = command(&mut ws, &format!("{kind}-{label}"), frame).await;
            assert_eq!(res["ok"], false, "{label} {kind} must be denied: {res}");
        }
    }
    assert!(mesh.b.data_dir().join("skills/kept").exists());
    assert!(matches!(
        settings_of(&mesh.b.host).mcp_servers.get("x"),
        Some(McpServerConfig::Stdio { enabled: true, .. })
    ));

    // A phone's own socket never pivots to another machine for these; a thread's skills stay as they were.
    for raw in [
        json!({"type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "remove_global_skill", "reqId": "r", "clientRequestId": "c", "name": "goat:kept", "machine": remote_machine()}),
        json!({"type": "remove_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "x", "machine": remote_machine()}),
        json!({"type": "patch_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "x",
            "enabled": true, "machine": remote_machine()}),
        json!({"type": "upsert_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "x",
            "server": {"transport": "stdio", "command": "/bin/x"}, "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    let thread_scan: ClientFrame = serde_json::from_value(json!({
        "type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c", "threadId": "t1", "machine": remote_machine()
    }))
    .unwrap();
    assert_eq!(
        phone_frame_policy(&thread_scan),
        PhoneFramePolicy::Scope("settings:write")
    );
    mesh.close().await;
}

/// A target that serves remote settings but not Skills & MCP answers `remote_outdated`
/// before the request leaves this host (an older peer would refuse the whole frame).
#[tokio::test]
async fn skills_mcp_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    write_skill(a.data_dir(), "home-skill");
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    for (req, frame) in [
        (
            "old-scan",
            json!({"type": "rescan_global_skills", "clientRequestId": "k1", "machine": remote_machine()}),
        ),
        (
            "old-rm",
            json!({"type": "remove_global_skill", "clientRequestId": "k2", "name": "goat:home-skill", "machine": remote_machine()}),
        ),
        (
            "old-mcp",
            json!({"type": "remove_mcp_server", "clientRequestId": "k3", "name": "x", "machine": remote_machine()}),
        ),
        (
            "old-add",
            json!({"type": "upsert_mcp_server", "clientRequestId": "k4", "name": "x",
                "server": {"transport": "stdio", "command": "/bin/x",
                    "env": {"K": {"kind": "value", "value": HOME_TYPED_ENV}}},
                "machine": remote_machine()}),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    }
    assert!(
        a.data_dir().join("skills/home-skill").exists(),
        "nothing runs on the home machine"
    );
    assert!(
        !tree_contains(a.data_dir(), HOME_TYPED_ENV),
        "a refused server is kept nowhere at home"
    );
    a.host.shutdown().await;
    server.abort();
}
