//! Two-host integration tests for Fleet > Routing's Remote MCP Connect on another machine over Pen 2
//! (`ui_remote_settings.fleet_routing/1`, `PeerRpcBody::UiSettings`): Mac A's window reads and changes Mac B's
//! Remote MCP Connect, which answers from Mac B's own state. It needs thread-control trust; workers, voters,
//! phones and older peers are refused.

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

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

fn routing(key: &str, request: Value) -> Value {
    json!({"type": "fleet_routing", "clientRequestId": key, "request": request, "machine": remote_machine()})
}

#[tokio::test]
async fn host_status_advertises_remote_fleet_routing() {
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
    assert_eq!(frame["remoteFleetRouting"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_mcp_connect_answers_from_the_target() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let status = command(
        &mut ws,
        "s-1",
        routing("s-k1", json!({"kind": "remoteMcpStatus"})),
    )
    .await;
    assert_eq!(status["ok"], true, "{status}");
    let on_b = WsHost::remote_mcp_status(&mesh.b.host).await.unwrap();
    assert_eq!(status["value"]["fleetRouting"], on_b, "{status}");

    // A change made from Mac A lands on Mac B only.
    let scoped = command(
        &mut ws,
        "set-1",
        routing(
            "set-k1",
            json!({"kind": "remoteMcpSettings", "defaultScope": "mcp:full"}),
        ),
    )
    .await;
    assert_eq!(scoped["ok"], true, "{scoped}");
    let on_b = WsHost::remote_mcp_status(&mesh.b.host).await.unwrap();
    let on_a = WsHost::remote_mcp_status(&mesh.a.host).await.unwrap();
    assert_eq!(on_b["defaultScope"], "mcp:full", "{on_b}");
    assert_eq!(on_a["defaultScope"], "mcp:read", "{on_a}");
    assert_eq!(scoped["value"]["fleetRouting"], on_b, "{scoped}");

    // Making a client token is Mac B's call: without a GOAT cloud account there it refuses, and no
    // token comes back.
    let grant = command(
        &mut ws,
        "g-1",
        routing("g-k1", json!({"kind": "remoteMcpGrant", "label": "Claude Web", "scope": "mcp:read", "ttlDays": 7})),
    )
    .await;
    assert_eq!(grant["ok"], false, "{grant}");
    assert!(grant["value"]["fleetRouting"]["token"].is_null(), "{grant}");

    // Without thread control on Mac B every Remote MCP step is refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    for (req, frame) in [
        ("s-2", routing("s-k2", json!({"kind": "remoteMcpStatus"}))),
        (
            "set-2",
            routing(
                "set-k2",
                json!({"kind": "remoteMcpSettings", "defaultScope": "mcp:read"}),
            ),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
    }
    let on_b = WsHost::remote_mcp_status(&mesh.b.host).await.unwrap();
    assert_eq!(on_b["defaultScope"], "mcp:full", "{on_b}");
    mesh.close().await;
}

fn settings_of(host: &goat2_host::core::Host) -> goat2_contracts::HostSettings {
    WsHost::watch_settings(host).unwrap().borrow().clone()
}

/// Mac B's proxy routing is read and changed from Mac A's window, with Mac B's own checks.
#[tokio::test]
async fn proxy_routing_is_read_and_changed_on_the_target_only() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let status = command(
        &mut ws,
        "rs-1",
        routing("rs-k1", json!({"kind": "runtimeStatus"})),
    )
    .await;
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(
        status["value"]["fleetRouting"]["managedRelay"]["allowProxy"], false,
        "{status}"
    );
    assert_eq!(
        status["value"]["fleetRouting"]["cliProxy"]["enabled"], false,
        "{status}"
    );

    let changed = command(
        &mut ws,
        "rset-1",
        routing(
            "rset-k1",
            json!({"kind": "routingSettings", "cliProxyEnabled": true,
            "cliProxyEndpoint": "http://127.0.0.1:8787"}),
        ),
    )
    .await;
    assert_eq!(changed["ok"], true, "{changed}");
    assert_eq!(
        changed["value"]["fleetRouting"]["cliProxy"]["routeClass"], "loopback",
        "{changed}"
    );
    let on_b = settings_of(&mesh.b.host);
    let on_a = settings_of(&mesh.a.host);
    assert!(on_b.cli_proxy_enabled);
    assert_eq!(
        on_b.cli_proxy_endpoint.as_deref(),
        Some("http://127.0.0.1:8787")
    );
    assert!(!on_a.cli_proxy_enabled, "nothing changes on Mac A");
    assert_eq!(on_a.cli_proxy_endpoint, None);

    // Mac B's own endpoint check: only loopback or Tailscale hosts.
    let refused = command(
        &mut ws,
        "rset-2",
        routing(
            "rset-k2",
            json!({"kind": "routingSettings", "cliProxyEndpoint": "http://example.com:8787"}),
        ),
    )
    .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        settings_of(&mesh.b.host).cli_proxy_endpoint.as_deref(),
        Some("http://127.0.0.1:8787")
    );

    // An empty endpoint clears it there.
    let cleared = command(
        &mut ws,
        "rset-3",
        routing(
            "rset-k3",
            json!({"kind": "routingSettings", "cliProxyEnabled": false, "cliProxyEndpoint": ""}),
        ),
    )
    .await;
    assert_eq!(cleared["ok"], true, "{cleared}");
    assert_eq!(settings_of(&mesh.b.host).cli_proxy_endpoint, None);

    // Without thread control on Mac B the routing change is refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let res = command(
        &mut ws,
        "rset-4",
        routing(
            "rset-k4",
            json!({"kind": "routingSettings", "tailscaleProxyRouting": true}),
        ),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert!(!settings_of(&mesh.b.host).tailscale_proxy_routing);
    mesh.close().await;
}

#[tokio::test]
async fn fleet_routing_without_settings_trust_is_refused() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ManageSettings);
    let res = command(
        &mut ws,
        "s-ms",
        routing("s-k-ms", json!({"kind": "remoteMcpStatus"})),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    mesh.close().await;
}

#[tokio::test]
async fn fleet_routing_denies_worker_voter_and_phone_peers() {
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
            &format!("s-{label}"),
            routing(&format!("s-k-{label}"), json!({"kind": "remoteMcpStatus"})),
        )
        .await;
        assert_eq!(res["ok"], false, "{label} must be denied: {res}");
    }
    let mut frame = routing("c", json!({"kind": "remoteMcpRevokeAll"}));
    frame["reqId"] = json!("r");
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    mesh.close().await;
}

/// A target that does not advertise Fleet routing answers `remote_outdated` before the request leaves.
#[tokio::test]
async fn fleet_routing_on_peer_without_capability_is_remote_outdated() {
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
        routing("k1", json!({"kind": "remoteMcpStatus"})),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    a.host.shutdown().await;
    server.abort();
}
