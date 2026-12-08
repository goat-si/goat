//! Settings > Appearance through the real server: host_status advertises appearanceSync,
//! read_appearance answers `<dataDir>/settings/client.json`, update_appearance saves the person's
//! theme mode, palette and imported themes there (the agent-owned environment theme and machine
//! color stay as they were) and every local window hears appearance_updated; invalid input and
//! unknown fields write nothing.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_frame(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    loop {
        let frame = next_frame(ws).await;
        if pred(&frame) {
            return frame;
        }
    }
}

async fn send(ws: &mut Ws, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

fn on_disk(file: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

fn dusk() -> Value {
    json!({
        "id": "custom-dusk",
        "label": "Dusk",
        "appearance": "dark",
        "colors": {"canvas": "#101014", "text": "#f5f5f5", "accent": "oklch(76.5% 0.177 163.223)"},
        "variants": {"light": {"canvas": "#ffffff", "text": "#111111"}},
        "updatedAt": "2026-12-08T00:00:00.000Z"
    })
}

#[tokio::test]
async fn appearance_is_read_saved_to_client_settings_and_pushed_to_every_window() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings").join("client.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    // What an agent left through appearance.theme_set and machine.color_set.
    let seeded = json!({
        "themeMode": "light",
        "customThemes": [],
        "environmentTheme": {
            "id": "agent-forest",
            "label": "Forest",
            "appearance": "dark",
            "colors": {"canvas": "#0b1a10", "text": "#f0f5f0"},
            "updatedAt": "2026-12-01T00:00:00Z"
        },
        "machineColor": {"color": "#0169cc", "label": "cobalt", "updatedAt": "2026-12-02T00:00:00Z"}
    });
    std::fs::write(
        &file,
        serde_json::to_vec(&json!({"version": 1, "settings": seeded})).unwrap(),
    )
    .unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let url = format!("{}?token=ui-secret", running.ready.ws_url);
    let (mut a, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let (mut b, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

    send(
        &mut a,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = until(&mut a, |f| f["type"] == "host_status").await;
    assert_eq!(status["appearanceSync"], true, "{status}");

    // A fresh window reads what the host keeps.
    send(
        &mut a,
        json!({"type": "read_appearance", "reqId": "g1", "clientRequestId": "c1"}),
    )
    .await;
    let got = until(&mut a, |f| f["reqId"] == "g1").await;
    assert_eq!(got["type"], "command_result", "{got}");
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got["value"]["appearance"], seeded);

    // Window A picks a mode, an imported theme and that palette: saved, answered, pushed to B.
    let mut expected = seeded.clone();
    expected["themeMode"] = json!("dark");
    expected["themeId"] = json!("custom-dusk");
    expected["customThemes"] = json!([dusk()]);
    send(
        &mut a,
        json!({"type": "update_appearance", "reqId": "u1", "clientRequestId": "c2",
            "themeMode": "dark", "themeId": "custom-dusk", "customThemes": [dusk()]}),
    )
    .await;
    let saved = until(&mut a, |f| f["reqId"] == "u1").await;
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["value"]["appearance"], expected);
    assert_eq!(on_disk(&file), json!({"version": 1, "settings": expected}));
    let pushed = until(&mut b, |f| f["type"] == "appearance_updated").await;
    assert_eq!(pushed["appearance"], expected);

    // Window B reads the same settings.
    send(
        &mut b,
        json!({"type": "read_appearance", "reqId": "g2", "clientRequestId": "c3"}),
    )
    .await;
    let got_b = until(&mut b, |f| f["reqId"] == "g2").await;
    assert_eq!(got_b["value"]["appearance"], expected);

    // themeId is trimmed; null or a blank id clears the palette (back to the default theme).
    for (req, theme_id, want) in [
        ("u2", json!("  grove "), json!("grove")),
        ("u3", json!(""), Value::Null),
        ("u4", json!("grove"), json!("grove")),
        ("u5", Value::Null, Value::Null),
    ] {
        send(
            &mut a,
            json!({"type": "update_appearance", "reqId": req, "clientRequestId": req, "themeId": theme_id}),
        )
        .await;
        let answer = until(&mut a, |f| f["reqId"] == req).await;
        assert_eq!(answer["ok"], true, "{answer}");
        match want.as_str() {
            Some(id) => expected["themeId"] = json!(id),
            None => {
                expected.as_object_mut().unwrap().remove("themeId");
            }
        }
        assert_eq!(answer["value"]["appearance"], expected, "{req}");
        let pushed = until(&mut b, |f| f["type"] == "appearance_updated").await;
        assert_eq!(pushed["appearance"], expected, "{req}");
    }
    let before_invalid = on_disk(&file);
    assert_eq!(before_invalid, json!({"version": 1, "settings": expected}));

    // Invalid input is refused invalid_params and writes nothing.
    let mut unsafe_color = dusk();
    unsafe_color["colors"]["canvas"] = json!("url(https://example.com/x.png)");
    let mut bad_appearance = dusk();
    bad_appearance["appearance"] = json!("sepia");
    let mut bad_id = dusk();
    bad_id["id"] = json!("custom dusk!");
    let mut bad_css = dusk();
    bad_css["css"] = json!("body { background: url(https://example.com/x.png); }");
    let too_many: Vec<Value> = (0..1000)
        .map(|i| {
            let mut theme = dusk();
            theme["id"] = json!(format!("custom-{i}"));
            theme
        })
        .collect();
    for (req, fields) in [
        ("x1", json!({"themeMode": "neon"})),
        ("x2", json!({"themeId": "not a theme id"})),
        ("x3", json!({"customThemes": [unsafe_color]})),
        ("x4", json!({"customThemes": [bad_appearance]})),
        ("x5", json!({"customThemes": [bad_id]})),
        ("x6", json!({"customThemes": [dusk(), dusk()]})),
        ("x7", json!({"customThemes": [bad_css]})),
        ("x8", json!({"customThemes": too_many})),
        // A valid field next to an invalid one changes nothing either.
        (
            "x9",
            json!({"themeMode": "light", "customThemes": [unsafe_text_color()]}),
        ),
    ] {
        let mut frame = json!({"type": "update_appearance", "reqId": req, "clientRequestId": req});
        for (key, value) in fields.as_object().unwrap() {
            frame[key] = value.clone();
        }
        send(&mut a, frame).await;
        let refused = until(&mut a, |f| f["reqId"] == req).await;
        assert_eq!(refused["type"], "command_result", "{refused}");
        assert_eq!(refused["ok"], false, "{req}: {refused}");
        assert_eq!(
            refused["error"]["reason"], "invalid_params",
            "{req}: {refused}"
        );
        assert_eq!(on_disk(&file), before_invalid, "{req}");
    }

    // A frame with a field the contract does not know (here an agent-owned one) is malformed.
    send(
        &mut a,
        json!({"type": "update_appearance", "reqId": "x10", "clientRequestId": "x10",
            "machineColor": {"color": "#ff0000"}}),
    )
    .await;
    let bad = until(&mut a, |f| f["type"] == "error").await;
    assert_eq!(bad["code"], "bad_frame", "{bad}");
    assert_eq!(on_disk(&file), before_invalid);

    // The refusals pushed nothing: the next appearance_updated B hears is the next real save.
    send(
        &mut a,
        json!({"type": "update_appearance", "reqId": "u6", "clientRequestId": "c6", "customThemes": []}),
    )
    .await;
    let cleared = until(&mut a, |f| f["reqId"] == "u6").await;
    assert_eq!(cleared["ok"], true, "{cleared}");
    expected["customThemes"] = json!([]);
    assert_eq!(cleared["value"]["appearance"], expected);
    let pushed = until(&mut b, |f| f["type"] == "appearance_updated").await;
    assert_eq!(pushed["appearance"], expected);
    assert_eq!(on_disk(&file), json!({"version": 1, "settings": expected}));
}

fn unsafe_text_color() -> Value {
    let mut theme = dusk();
    theme["colors"]["text"] = json!("red; background: url(x)");
    theme
}
