use super::super::tests::{canvas, parse};
use super::*;
use serde_json::{Value, json};

/// An app without a page or a program: a server, a webhook and rows in the sidebar.
fn bridge() -> Value {
    json!({
        "schemaVersion": 1, "id": "chat-bridge", "slug": "chat_bridge", "name": "Chat Bridge", "level": 2,
        "runtime": {"remoteMcp": {
            "url": "https://bridge.example.com/mcp", "auth": "bearer_secret", "secretSlot": "token"
        }},
        "network": {"allowlist": ["https://API.example.com/"]},
        "secrets": [
            {"slot": "token", "label": "Token", "target": "remote_mcp_bearer"},
            {"slot": "hook_key", "label": "Webhook key", "target": "webhook_hmac"}
        ],
        "webhooks": [{"id": "incoming", "secretSlot": "hook_key"}],
        "ui": {"slots": ["sidebar"], "defaultSlot": "sidebar", "sidebar": {
            "items": [{"id": "room", "title": "Room", "badgeCount": 2, "dotColor": "accent"}],
            "action": {"tool": "refresh", "label": "Refresh"}
        }},
        "mcp": {"namespace": "app.chat_bridge", "tools": [{"name": "refresh"}]}
    })
}

/// Each change breaks one rule of an app that connects somewhere.
#[test]
fn a_bridge_that_breaks_one_rule_is_refused() {
    assert!(parse(&bridge()).is_ok());
    let (server, origin) = ("/runtime/remoteMcp/url", "/network/allowlist/0");
    for (pointer, bad) in [
        ("/runtime", json!({})),
        (server, json!("http://bridge.example.com/mcp")),
        (server, json!("http://127.0.0.1:8080/mcp")),
        (server, json!("https://169.254.169.254/mcp")),
        (server, json!("https://[::1]/mcp")),
        (server, json!("https://metadata.google.internal/mcp")),
        (server, json!("https://localhost/mcp")),
        (server, json!("https://a:b@bridge.example.com/mcp")),
        (
            server,
            json!("https:///bridge.example.com@evil.example/mcp"),
        ),
        (server, json!("https:/u:pw@evil.example/x://y")),
        (server, json!("https://bridge.example.com/mcp?token=x")),
        ("/runtime/remoteMcp/secretSlot", json!("hook_key")),
        (origin, json!("https://*.example.com")),
        (origin, json!("http://api.example.com")),
        (origin, json!("https://api.example.com/v1")),
        (origin, json!("https://api.example.com;frame-src")),
        ("/secrets/1/slot", json!("token")),
        ("/secrets/1/target", json!("sidecar_env")),
        ("/webhooks/0/secretSlot", json!("token")),
        ("/webhooks/0/id", json!("../incoming")),
        ("/ui/sidebar/action/tool", json!("wipe")),
        ("/ui/sidebar/items/0/title", json!(" ")),
        ("/ui/sidebar/items/0/badgeCount", json!(1_u64 << 53)),
        (
            "/ui/sidebar",
            json!({"mode": "micro_frame", "entry": "../up.html"}),
        ),
    ] {
        let mut manifest = bridge();
        *manifest.pointer_mut(pointer).unwrap() = bad;
        assert!(parse(&manifest).is_err(), "{pointer}: {manifest}");
    }
}

/// A window reads the owner's connections out of the manifest, in the form a browser compares them.
#[test]
fn the_owner_decides_where_an_app_connects() {
    let app = parse(&bridge()).unwrap();
    let declared = app.bridge().unwrap();
    let origins = ["https://api.example.com", "https://bridge.example.com"];
    assert_eq!(declared.network.allowlist, origins);
    let set = |url: &str, allowlist: &[&str]| {
        let bridge = json!({
            "remoteMcp": {"url": url, "auth": "oauth2"}, "network": {"allowlist": allowlist}
        });
        app.owner_bridge(serde_json::from_value(bridge).unwrap())
    };
    // A server on this machine, which no manifest may name. The pages of the app do not reach it.
    let here = set("http://127.0.0.1:8080/mcp", &[]).unwrap();
    assert!(here.network.allowlist.is_empty() && !here.is_empty());
    let server = here.remote_mcp.as_ref().unwrap();
    assert_eq!(server.origin().unwrap(), "http://127.0.0.1:8080");
    assert_eq!(app.bearer_slot(server), Some("token"));
    for private in ["http://192.168.0.4/mcp", "http://bridge.example.com/mcp"] {
        assert!(set(private, &[]).is_err(), "{private}");
    }
    let fewer = set("https://bridge.example.com/mcp", &[]).unwrap();
    assert!(!fewer.is_within(&declared), "another way to sign in");
    let nowhere = GoatAppBridge::default();
    assert!(nowhere.is_within(&fewer) && !fewer.is_within(&nowhere));

    assert_eq!(server.secret_slot.as_deref(), Some("token"), "the only one");
    let shown = json!(app.for_window(&here));
    assert_eq!(shown["runtime"]["remoteMcp"]["auth"], "oauth2");
    assert_eq!(shown["network"], json!({"allowlist": []}));
    let mut plain = canvas();
    plain.as_object_mut().unwrap().remove("mcp");
    let shown = json!(parse(&plain).unwrap().for_window(&nowhere));
    assert_eq!(
        shown["mcp"],
        json!({"namespace": "app.goat_canvas", "tools": []})
    );
    assert_eq!(shown.get("network"), None);
}
