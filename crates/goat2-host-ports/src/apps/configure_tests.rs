use serde_json::json;

use super::super::manage::tests::*;
use super::*;

/// An app without a page or a program, and everything its owner sets in a window.
#[tokio::test]
async fn an_owner_connects_an_app_that_has_no_page() {
    let r = rig(&[]);
    let manifest = json!({
        "schemaVersion": 1, "id": "bridge", "slug": "bridge", "name": "Bridge", "level": 2,
        "runtime": {"remoteMcp": {"url": "https://a.example.com/mcp", "auth": "bearer_secret"}},
        "secrets": [
            {"slot": "token", "target": "remote_mcp_bearer"}, {"slot": "key", "target": "webhook_hmac"}
        ],
        "webhooks": [{"id": "in", "secretSlot": "key"}],
        "mcp": {"namespace": "app.bridge", "tools": [{"name": "send"}]}
    });
    let path = folder(&r.dir.path().join("bridge"), &manifest, "");
    let app = r.rpc("install_local", json!({"path": path})).await.unwrap()["app"].clone();
    assert_eq!(app["manifest"].get("ui"), None);
    assert_eq!(
        (&app["bundleBytes"], &app["railPinned"]),
        (&json!(0), &json!(false))
    );

    let set = async |op: &str, mut body: Value| {
        body["appId"] = json!("bridge");
        r.rpc(op, body).await.map(|done| done["app"].clone())
    };
    let refused = |reason: &str| Err(reason.into());
    let pin = json!({"slot": "rail", "pinned": true});
    assert_eq!(set("pin_rail", pin).await, refused("invalid_app"));
    let bind = json!({"slot": "token", "vaultKeyRef": "BRIDGE_TOKEN"});
    let bound = set("bind_secret", bind.clone()).await;
    assert_eq!(bound, refused("secret_not_found"));
    r.secret("ANYWHERE", &[], BEARER);
    let anywhere = json!({"slot": "token", "vaultKeyRef": "ANYWHERE"});
    let bound = set("bind_secret", anywhere).await;
    assert_eq!(bound, refused("secret_no_site"));
    let entry = r.secret("BRIDGE_TOKEN", &["a.example.com"], BEARER);
    // By its name. The answer has its id, as a window lists it.
    let bound = set("bind_secret", bind).await;
    assert_eq!(bound.unwrap()["secretBindings"], json!({"token": entry}));
    let no_ref = json!({"slot": "token", "vaultKey": "bridge-token"});
    assert_eq!(set("bind_secret", no_ref).await, refused("invalid_request"));

    let allow = json!({"network": {"allowlist": ["https://a.example.com"]}});
    let mut server = json!({"url": "https://a.example.com/v2/mcp", "auth": "oauth2"});
    let bridge = json!({"remoteMcp": server, "network": {"allowlist": []}});
    let app = set("set_bridge", bridge).await.unwrap();
    // The answer names the secret that goes there, also when the owner did not.
    server["secretSlot"] = json!("token");
    assert_eq!(app["manifest"]["runtime"]["remoteMcp"], server);
    assert_eq!(app["manifest"]["network"], allow["network"]);
    assert_eq!(app["permissions"]["network"], true);
    assert_eq!(app["secretBindings"], json!({"token": entry}));
    assert_eq!(
        set("set_bridge", json!({})).await,
        refused("invalid_request")
    );
    let away = json!({"network": {"allowlist": []}});
    let app = set("set_bridge", away).await.unwrap();
    assert_eq!(app["permissions"]["network"], false);
    let on = json!({"permissions": {"network": true}});
    assert_eq!(set("set_permissions", on).await, refused("invalid_app"));

    let gone = json!({"hookId": "in", "target": {"threadId": "thr_gone"}});
    assert_eq!(set("bind_webhook", gone).await, refused("invalid_request"));
    let wake = json!({"hookId": "in", "target": {"threadId": "thr_1"}});
    let app = set("bind_webhook", wake).await.unwrap();
    assert_eq!(app["webhookBindings"], json!({"in": {"threadId": "thr_1"}}));
    let nobody = json!({"hookId": "in", "target": null});
    let app = set("bind_webhook", nobody).await.unwrap();
    assert_eq!(app["webhookBindings"], json!({}));
    let tool = |name: &str| json!({"tool": name, "args": {}});
    assert_eq!(
        set("call_tool", tool("wipe")).await,
        refused("app_not_available")
    );
    assert_eq!(
        set("call_tool", tool("send")).await,
        refused("app_not_connected")
    );
}
