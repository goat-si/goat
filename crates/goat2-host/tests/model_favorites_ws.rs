//! goat-si/goat#6330 through the real server: model picker stars are a host setting saved with
//! update_settings.setModelFavorites (the field a paired phone may send with settings:write); they are stored in
//! settings.json and broadcast on subscribe_settings, and a malformed or over-full change is refused without
//! changing the list.

use goat2_host_testkit as _;

use serde_json::{Value, json};

#[path = "support/settings_ws.rs"]
mod settings_ws;
use settings_ws::*;

fn change(provider: &str, model: &str, favorite: bool) -> Value {
    json!({"provider": provider, "model": model, "favorite": favorite})
}

#[tokio::test]
async fn model_favorites_save_broadcast_and_refuse_bad_changes() {
    let dir = tempfile::tempdir().unwrap();
    let running = start(dir.path()).await;
    let mut ws = connect(&running).await;

    send(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "s1"}),
    )
    .await;
    let initial = until(&mut ws, |f| f["type"] == "settings").await;
    // An empty list is left out of the feed; the phone hello's model_favorites capability says this
    // host keeps stars.
    assert!(
        initial["settings"].get("modelFavorites").is_none(),
        "{initial}"
    );

    let on_disk = || -> Value {
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap()
    };
    let mut step = 0;
    let mut save = async |ws: &mut Ws, changes: Value| -> Value {
        step += 1;
        send(
            ws,
            json!({"type": "update_settings", "reqId": format!("r-{step}"), "clientRequestId": format!("c-{step}"), "setModelFavorites": changes}),
        )
        .await;
        // The answer and the settings broadcast may arrive in either order.
        let (mut answered, mut saved) = (false, None);
        while !answered || saved.is_none() {
            let frame = next_frame(ws).await;
            if frame["reqId"] == format!("r-{step}") {
                assert_eq!(frame["ok"], true, "{frame}");
                answered = true;
            } else if frame["type"] == "settings" {
                saved = Some(frame["settings"]["modelFavorites"].clone());
            }
        }
        saved.unwrap()
    };

    // Stars append in order, a repeat star keeps its place, an unstar removes.
    let saved = save(
        &mut ws,
        json!([
            change("codex", "gpt-6-luna", true),
            change("claudeAgent", "claude-opus-5-5", true),
            change("codex", "gpt-6-luna", true),
        ]),
    )
    .await;
    let both = json!([
        {"provider": "codex", "model": "gpt-6-luna"},
        {"provider": "claudeAgent", "model": "claude-opus-5-5"},
    ]);
    assert_eq!(saved, both);
    assert_eq!(on_disk()["settings"]["modelFavorites"], both);
    let saved = save(&mut ws, json!([change("codex", "gpt-6-luna", false)])).await;
    let one = json!([{"provider": "claudeAgent", "model": "claude-opus-5-5"}]);
    assert_eq!(saved, one);
    assert_eq!(on_disk()["settings"]["modelFavorites"], one);

    for (idx, bad) in [
        json!(null),
        json!([change("../etc", "m", true)]),
        json!([change("codex", " padded ", true)]),
        json!([change("codex", "", true)]),
        json!([{"provider": "codex", "model": "m"}]),
        json!(
            (0..257)
                .map(|i| change("codex", &format!("m{i}"), true))
                .collect::<Vec<_>>()
        ),
    ]
    .into_iter()
    .enumerate()
    {
        send(
            &mut ws,
            json!({"type": "update_settings", "reqId": format!("r-bad-{idx}"), "clientRequestId": format!("c-bad-{idx}"), "setModelFavorites": bad}),
        )
        .await;
        let refused = next_frame(&mut ws).await;
        assert_ne!(refused["type"], "settings", "{refused}");
        assert_ne!(refused["ok"], true, "{refused}");
    }
    assert_eq!(on_disk()["settings"]["modelFavorites"], one);

    // A list at the cap refuses one more star and keeps every star it has.
    let fill: Vec<Value> = (0..255)
        .map(|i| change("codex", &format!("m{i}"), true))
        .collect();
    let full = save(&mut ws, json!(fill)).await;
    assert_eq!(full.as_array().map(Vec::len), Some(256));
    send(
        &mut ws,
        json!({"type": "update_settings", "reqId": "r-over", "clientRequestId": "c-over", "setModelFavorites": [change("codex", "one-more", true)]}),
    )
    .await;
    let refused = until(&mut ws, |f| f["reqId"] == "r-over").await;
    assert_ne!(refused["ok"], true, "{refused}");
    assert_eq!(on_disk()["settings"]["modelFavorites"], full);
}
