//! goat-si/goat#4257 through the real server: the provider order is a host setting the local UI saves with
//! update_settings; it is stored in settings.json and broadcast on subscribe_settings, and a malformed list (a repeat,
//! a bad id, null, more than 128) is refused without changing it.

use goat2_host_testkit as _;

use serde_json::{Value, json};

#[path = "support/settings_ws.rs"]
mod settings_ws;
use settings_ws::*;

#[tokio::test]
async fn provider_order_saves_broadcasts_and_refuses_bad_lists() {
    let dir = tempfile::tempdir().unwrap();
    let running = start(dir.path()).await;
    let mut ws = connect(&running).await;

    send(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "s1"}),
    )
    .await;
    let initial = until(&mut ws, |f| f["type"] == "settings").await;
    assert_eq!(initial["settings"]["providerOrder"], json!([]));

    let order = json!(["omo", "pi", "claudeAgent-2", "codex"]);
    send(
        &mut ws,
        json!({"type": "update_settings", "reqId": "r-order", "clientRequestId": "c-order", "providerOrder": order}),
    )
    .await;
    let saved = until(&mut ws, |f| f["reqId"] == "r-order").await;
    assert_eq!(saved["ok"], true, "{saved}");
    let broadcast = until(&mut ws, |f| f["type"] == "settings").await;
    assert_eq!(broadcast["settings"]["providerOrder"], order);
    let on_disk = || -> Value {
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap()
    };
    assert_eq!(on_disk()["settings"]["providerOrder"], order);

    for (idx, bad) in [
        json!(["omo", "omo"]),
        json!(["../etc"]),
        json!(null),
        json!((0..129).map(|i| format!("p{i}")).collect::<Vec<_>>()),
    ]
    .into_iter()
    .enumerate()
    {
        send(
            &mut ws,
            json!({"type": "update_settings", "reqId": format!("r-bad-{idx}"), "clientRequestId": format!("c-bad-{idx}"), "providerOrder": bad}),
        )
        .await;
        let refused = next_frame(&mut ws).await;
        assert_ne!(refused["type"], "settings", "{refused}");
        assert_ne!(refused["ok"], true, "{refused}");
    }
    assert_eq!(on_disk()["settings"]["providerOrder"], order);
}
