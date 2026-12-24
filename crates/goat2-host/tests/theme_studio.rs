//! Settings > Appearance customization through the real server: the capability flag, a person's sidebar rows, a
//! theme's background picture (as the desktop window asks for it) and theme import.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = message {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if pred(&frame) {
                return frame;
            }
        }
    }
}

async fn update(ws: &mut Ws, req: &str, fields: Value) -> Value {
    let mut frame = json!({"type": "update_appearance", "reqId": req, "clientRequestId": req});
    for (key, value) in fields.as_object().unwrap() {
        frame[key] = value.clone();
    }
    ws.send(Message::text(frame.to_string())).await.unwrap();
    until(ws, |f| f["reqId"] == req).await
}

fn png(len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x08\0\0\0\x08".to_vec();
    bytes.resize(len.max(33), 0);
    bytes
}

struct Api {
    base: String,
    http: reqwest::Client,
}

impl Api {
    fn call(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http.request(method, format!("{}{path}", self.base))
    }

    /// As the desktop window calls: its own origin and the token.
    fn ui(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.call(method, path)
            .header("origin", "goat2://app")
            .header("sec-fetch-site", "cross-site")
            .bearer_auth("ui-secret")
    }

    /// As an img or CSS url() in that window asks: no origin, no token.
    fn img(&self, path: &str) -> reqwest::RequestBuilder {
        self.call(Method::GET, path)
            .header("sec-fetch-site", "cross-site")
            .header("sec-fetch-mode", "no-cors")
            .header("sec-fetch-dest", "image")
    }
}

async fn answer(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_person_customizes_a_theme_through_the_running_host() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start_with_engine(
        HostConfig {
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
        },
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let ws_url = &running.ready.ws_url;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{ws_url}?token=ui-secret"))
        .await
        .unwrap();
    let api = Api {
        base: ws_url
            .replace("ws://", "http://")
            .trim_end_matches("/ws")
            .to_owned(),
        http: reqwest::Client::new(),
    };

    // The flag clients wait for.
    ws.send(Message::text(
        json!({"type": "subscribe_host_status", "subId": "s"}).to_string(),
    ))
    .await
    .unwrap();
    let status = until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(status["themeStudio"], true, "{status}");

    // A VS Code theme is converted, then saved like any other.
    let import = "/api/appearance/themes/import/vscode";
    let source = "{ // night\n \"colors\": {\"editor.background\": \"#101418\",}, }";
    let (status, imported) = answer(
        api.ui(Method::POST, import)
            .json(&json!({"json": source, "name": "night-owl.json"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    let theme = &imported["theme"];
    assert_eq!(theme["id"], "custom-night-owl");
    let as_object =
        json!({"json": {"name": "Night Owl", "colors": {"editor.background": "#101418"}}});
    let (_, same) = answer(api.ui(Method::POST, import).json(&as_object)).await;
    assert_eq!(same["theme"]["colors"], theme["colors"]);
    let (status, refused) = answer(api.ui(Method::POST, import).json(&json!({"json": "{"}))).await;
    assert_eq!(
        (status, &refused["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!("invalid_json"))
    );

    // 100,000 bytes of CSS with a local picture are taken; a remote one is not.
    let mut styled = theme.clone();
    let rule =
        "[data-slot=\"sidebar\"] { background-image: url(data:image/png;base64,iVBORw0KGgo=); }\n";
    let filler = ".chat-markdown { color: #ffffff; }\n";
    let css = format!(
        "{rule}{}",
        filler.repeat((100_000 - rule.len()) / filler.len())
    );
    assert!(css.len() > 99_900);
    styled["css"] = json!(css);
    let saved = update(
        &mut ws,
        "u1",
        json!({"customThemes": [styled], "themeId": "custom-night-owl"}),
    )
    .await;
    assert_eq!(saved["ok"], true, "{}", saved["error"]);
    let mut remote = theme.clone();
    remote["css"] = json!(".chat-markdown { background: \\75rl(https://e.example/x.png); }");
    let refused = update(&mut ws, "u2", json!({"customThemes": [remote]})).await;
    assert_eq!(refused["error"]["reason"], "invalid_params");

    // The person's own row arrangement: merged, no review, and cleared by an empty one.
    let slots = json!({"top": ["projectIcon", "projectName", "spacer", "time"], "middle": ["title:wrap"],
        "hidden": ["branch"], "keep": ["bottom"]});
    let arranged = update(&mut ws, "u3", json!({"layout": {"sidebarRowSlots": slots}})).await;
    assert_eq!(
        arranged["value"]["appearance"]["layout"]["sidebarRowSlots"],
        slots
    );
    assert!(arranged["value"]["appearance"].get("themeReview").is_none());
    let chat = update(&mut ws, "u4", json!({"layout": {"chatWidth": "wide"}})).await;
    let layout = json!({"sidebarRowSlots": slots, "chatWidth": "wide"});
    assert_eq!(chat["value"]["appearance"]["layout"], layout);
    let hidden = update(
        &mut ws,
        "u5",
        json!({"layout": {"sidebarRowSlots": {"hidden": ["title"]}}}),
    )
    .await;
    assert_eq!(hidden["error"]["reason"], "invalid_params", "{hidden}");
    let cleared = update(&mut ws, "u6", json!({"layout": {"sidebarRowSlots": {}}})).await;
    assert_eq!(
        cleared["value"]["appearance"]["layout"],
        json!({"chatWidth": "wide"})
    );

    // The picture: put with the token, shown by an img without one, pushed to every window.
    let path = "/api/appearance/themes/custom-night-owl/background";
    let put = |path: &str, bytes: Vec<u8>| api.ui(Method::PUT, path).body(bytes);
    let (status, uploaded) = answer(put(path, png(16 * 1024 * 1024))).await;
    assert_eq!(status, StatusCode::OK, "{uploaded}");
    let picture = &uploaded["backgroundImage"];
    assert_eq!(picture["mimeType"], "image/png");
    let pushed = until(&mut ws, |f| {
        f["type"] == "appearance_updated"
            && f["appearance"]["customThemes"][0]["backgroundImage"].is_object()
    })
    .await;
    assert_eq!(
        &pushed["appearance"]["customThemes"][0]["backgroundImage"],
        picture
    );
    let url = picture["url"].as_str().unwrap();
    let shown = api.img(url).send().await.unwrap();
    assert_eq!(shown.status(), StatusCode::OK);
    let header = |name: &str| shown.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "image/png");
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert!(header("cache-control").contains("immutable"));
    assert_eq!(shown.bytes().await.unwrap().len(), 16 * 1024 * 1024);

    // Without the key or the token there is nothing to see; a stranger's page cannot write.
    let wrong_key = format!("{path}?v={}", "0".repeat(32));
    for hidden in [
        path,
        &wrong_key,
        "/api/appearance/themes/other/background?v=0",
    ] {
        assert_eq!(
            api.img(hidden).send().await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        api.ui(Method::GET, path).send().await.unwrap().status(),
        StatusCode::OK
    );
    let no_token = api.call(Method::PUT, path).body(png(0));
    assert_eq!(answer(no_token).await.0, StatusCode::UNAUTHORIZED);
    for (method, path) in [
        (Method::DELETE, path),
        (Method::POST, import),
        (Method::GET, "/api/appearance/themes/open-vsx/search?q=x"),
        (Method::POST, "/api/appearance/themes/import/open-vsx"),
    ] {
        let status = api
            .call(method, path)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
    }
    let stranger = api
        .call(Method::PUT, path)
        .header("origin", "https://e.example")
        .header("sec-fetch-site", "cross-site")
        .bearer_auth("ui-secret")
        .body(png(0));
    assert_eq!(
        stranger.send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    for (request, status, code) in [
        (
            put(path, png(16 * 1024 * 1024 + 1)),
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
        ),
        (
            put(path, b"<svg/>".to_vec()),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_image",
        ),
        (
            put("/api/appearance/themes/grove/background", png(0)),
            StatusCode::NOT_FOUND,
            "theme_not_found",
        ),
        (
            put("/api/appearance/themes/..%2f..%2fx/background", png(0)),
            StatusCode::BAD_REQUEST,
            "invalid_theme_id",
        ),
        (
            api.ui(Method::POST, "/api/appearance/themes/import/open-vsx")
                .json(&json!({"namespace": "../x", "name": "y"})),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            api.ui(Method::GET, "/api/appearance/themes/open-vsx/search?q="),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
    ] {
        let (got, body) = answer(request).await;
        assert_eq!(
            (got, &body["error"]["code"]),
            (status, &json!(code)),
            "{body}"
        );
    }
    // The refusals left the picture alone.
    assert_eq!(api.img(url).send().await.unwrap().status(), StatusCode::OK);

    // The Theme Studio saves marks beside colors, also inside one mode. They stay, and so does the picture it left out.
    let mut marked = theme.clone();
    marked["marks"] = json!({"shape": "band", "intensity": "high", "ranks": {"1": "#f5b83d"}});
    marked["variants"] = json!({"dark": {"canvas": "#101418", "text": "#f1f2f5",
        "marks": {"tones": {"warn": "#d9663f"}}}});
    let saved = update(&mut ws, "u7", json!({"customThemes": [marked]})).await;
    assert_eq!(saved["ok"], true, "{}", saved["error"]);
    let kept = &saved["value"]["appearance"]["customThemes"][0];
    for part in ["marks", "variants"] {
        assert_eq!(kept[part], marked[part]);
    }
    assert_eq!(&kept["backgroundImage"], picture);

    assert_eq!(
        answer(api.ui(Method::DELETE, path)).await,
        (StatusCode::OK, json!({"removed": true}))
    );
    assert_eq!(
        answer(api.ui(Method::DELETE, path)).await,
        (StatusCode::OK, json!({"removed": false}))
    );
    assert_eq!(
        api.img(url).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}
