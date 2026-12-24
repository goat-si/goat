//! The 1Password accounts of a machine over its WebSocket, and of a linked machine over Pen 2
//! (ui_remote_settings.secret_providers/1).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::api::WsHost;
use goat2_host::ws::peer::PeerCapability;
use goat2_host::ws::router;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

mod remote_settings_support;
use remote_settings_support::*;

const PATH: &str = "op://CanaryVault/CanaryItem/field";

async fn ask(ws: &mut UiSocket, machine: Option<Value>, request: Value) -> Value {
    let req_id = uuid::Uuid::new_v4().to_string();
    let mut frame = json!({"type": "secret_providers", "reqId": req_id, "clientRequestId": req_id, "request": request});
    if let Some(machine) = machine {
        frame["machine"] = machine;
    }
    send_json(ws, frame).await;
    let reply = read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id.as_str()
    })
    .await;
    assert!(!reply.to_string().contains("Canary"), "{reply}");
    reply
}

fn accounts(reply: &Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    reply["value"]["secretProviders"]["accounts"].clone()
}

fn revision(reply: &Value) -> Value {
    reply["value"]["secretProviders"]["revision"].clone()
}

async fn run(host: &TestHost, frame: Value) -> Value {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    serde_json::to_value(WsHost::command(&host.host, frame).await.unwrap()).unwrap()
}

#[tokio::test]
async fn an_account_in_use_is_removed_only_after_the_uses_were_seen() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let header = json!({"kind": "reference", "reference": {"provider": "work", "reference": PATH}});
    run(
        &mesh.a,
        json!({"type": "upsert_mcp_server", "reqId": "m", "clientRequestId": "m", "name": "search", "server": {
            "transport": "http", "enabled": true, "url": "https://mcp.example.com/mcp",
            "headers": {"Authorization": header}}}),
    )
    .await;
    let folder = tempfile::tempdir().unwrap();
    for (title, account) in [
        ("Website", "team.1password.com"),
        ("Other", "my.1password.com"),
    ] {
        let root = folder.path().join(title);
        std::fs::create_dir(&root).unwrap();
        let created = run(
            &mesh.a,
            json!({"type": "create_project", "reqId": title, "clientRequestId": title, "title": title,
                "workspaceRoot": root}),
        )
        .await;
        let id = &created["projectCreated"]["id"];
        let key = format!("{title}-secrets");
        run(
            &mesh.a,
            json!({"type": "update_project", "reqId": key, "clientRequestId": key, "projectId": id,
                "secrets": {"onePasswordAccount": account, "env": [{"key": "TOKEN", "reference": PATH}]}}),
        )
        .await;
    }
    let empty = ask(&mut ws, None, json!({"op": "list"})).await;
    let work = json!({"id": "work", "account": "team.1password.com"});
    let set = json!({"op": "set", "account": work, "revision": revision(&empty)});
    let added = ask(&mut ws, None, set).await;
    let uses =
        json!([{"kind": "project", "name": "Website"}, {"kind": "mcp_server", "name": "search"}]);
    let used = ask(&mut ws, None, json!({"op": "where_used", "id": "work"})).await;
    assert_eq!(used["value"]["secretProviders"]["uses"], uses);

    let mut remove = json!({"op": "remove", "id": "work", "revision": revision(&added)});
    let kept = ask(&mut ws, None, remove.clone()).await;
    assert_eq!(accounts(&kept), json!([work]));
    assert_eq!(kept["value"]["secretProviders"]["uses"], uses);
    remove["inUseConfirmed"] = json!(true);
    let removed = ask(&mut ws, None, remove).await;
    assert_eq!(accounts(&removed), json!([]));
    mesh.close().await;
}

#[tokio::test]
async fn accounts_are_edited_here_and_on_a_linked_machine() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let work =
        json!({"id": "work", "label": "Work", "account": "team.1password.com", "vault": "Dev"});
    for machine in [Some(remote_machine()), None] {
        let empty = ask(&mut ws, machine.clone(), json!({"op": "list"})).await;
        assert_eq!(accounts(&empty), json!([]));
        let set = json!({"op": "set", "account": work, "revision": revision(&empty)});
        let added = ask(&mut ws, machine.clone(), set.clone()).await;
        assert_eq!(accounts(&added), json!([work]));
        let late = ask(&mut ws, machine.clone(), set).await;
        assert_eq!(late["error"]["reason"], "accounts_changed", "{late}");
        let listed = ask(&mut ws, machine.clone(), json!({"op": "list"})).await;
        assert_eq!(revision(&listed), revision(&added));
        let remove = json!({"op": "remove", "id": "work", "revision": revision(&added)});
        let removed = ask(&mut ws, machine, remove).await;
        assert_eq!(accounts(&removed), json!([]));
    }
    for host in [&mesh.a, &mesh.b] {
        assert!(host.data_dir().join("secret-providers.json").is_file());
    }

    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let refused = ask(&mut ws, Some(remote_machine()), json!({"op": "list"})).await;
    assert_eq!(refused["ok"], false, "{refused}");
    mesh.close().await;
}

/// A test can bring up a prompt on the computer. A request that a proxy passed on may come from anywhere.
#[tokio::test]
async fn a_browser_that_is_somewhere_else_is_refused() {
    let mesh = Mesh::new().await;
    let mut request = format!("{}?token=ui-token", mesh.url)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", "203.0.113.7".parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(request).await.unwrap().0;
    for machine in [None, Some(remote_machine())] {
        let refused = ask(&mut ws, machine, json!({"op": "list"})).await;
        assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    }
    mesh.close().await;
}

#[tokio::test]
async fn an_older_machine_is_never_sent_the_request() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let old = ask(&mut ws, Some(remote_machine()), json!({"op": "list"})).await;
    assert_eq!(old["error"]["reason"], "remote_outdated", "{old}");
    a.host.shutdown().await;
    server.abort();
}
