// discipline-allow: test-no-duplicate-sibling-file apps have no other test on the whole host to extend
// discipline-allow: test-bloat-ratio only this crate sees the MCP router, the HTTP routes, the frames, a whole bridge and who may work in a page
//! GOAT apps on the live host: the person's HTTP routes and their token, and a tool call from the MCP
//! router through an open frame and back, for each kind of caller. `goat_apps/bridge.rs` has the bridge.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_contracts::goat_app::{GoatAppSource, GoatAppWindowEvent};
use goat2_contracts::{InputId, RequestKind, RuntimeMode, ThreadId};
use goat2_host::api::{McpGrant, McpHost as _, SurfaceError, SurfaceResult, WsHost as _};
use goat2_host::core::Host;
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeCall, FakeEngine};
use goat2_host::http_guard::HttpGuard;
use goat2_host::mcp::Service;
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host_assets::app_bundle::archive::repository_zip;
use goat2_host_kit::primitives::now_ms;
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::{
    make_host_with_artifacts, start_thread_with_options,
};
use goat2_host_ports::apps::secrets::AppVault;
use goat2_host_ports::apps::source::AppSource;
use goat2_host_ports::apps::{AppParts, AppsHub};
use goat2_host_store::apps::AppStore;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

#[path = "goat_apps/bridge.rs"]
mod bridge;
#[path = "support/fake_config.rs"]
mod fake_config;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const TOKEN: &str = "ui-apps-token";
const TOOL: &str = "app.canvas.read_layers";
/// A PNG of 4 by 2 pixels.
const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR42mMQqYiCIwZkDgBbWgcx1DvrswAAAABJRU5ErkJggg==";
/// What a GOAT says that somebody runs, where no app has a secret or a webhook yet.
const NOT_YET: &str = "app_secrets_not_available";

struct Repository;

#[async_trait]
impl AppSource for Repository {
    async fn archive(&self, source: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>> {
        let id = &source.repo;
        let mut manifest = json!({
            "schemaVersion": 1, "id": id, "slug": id, "name": "Canvas", "level": 1,
            "runtime": {"entry": "dist/index.html", "wasm": true},
            "ui": {
                "slots": ["tab"], "defaultSlot": "tab",
                "sidebar": {"mode": "micro_frame", "entry": "dist/panel.html"}
            },
            "permissions": {"storage": true},
            "mcp": {"namespace": format!("app.{id}"), "tools": [{"name": "read_layers"}]}
        });
        if id == "sketch" {
            manifest["ui"].as_object_mut().unwrap().remove("sidebar");
        }
        let files: [(&str, &[u8]); 3] = [
            ("goat-app.json", &manifest.to_string().into_bytes()),
            (
                "dist/index.html",
                b"<!doctype html><script src=\"app.js\"></script>",
            ),
            ("dist/app.js", b"start()"),
        ];
        let mut files = files.to_vec();
        files.push(("dist/engine.wasm", b"\0asm"));
        files.push(("dist/panel.html", b"<p>panel</p>"));
        Ok(repository_zip(&source.commit_sha, &files))
    }
}

struct Rig {
    host: Host,
    codex: FakeEngine,
    /// The token of the agent in the rig's thread.
    agent: String,
    apps: Arc<AppsHub>,
    _data: tempfile::TempDir,
    _workspace: tempfile::TempDir,
    service: Service,
    grant: McpGrant,
    base: String,
    http: reqwest::Client,
}

async fn rig() -> Rig {
    let (host, codex, data) = make_host_with_artifacts().await;
    let data_dir = &host.options().data_dir;
    let store = AppStore::open(data_dir, Arc::new(now_ms)).unwrap();
    let parts = AppParts {
        source: Arc::new(Repository),
        vault: AppVault::with_secrets(data_dir, host.settings_store().clone()),
        ..goat2_host_mcp_dispatch::goat_apps::parts(&host)
    };
    let apps = AppsHub::new(Arc::new(store), parts);
    apps.serve(data_dir);
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().display().to_string();
    let mode = RuntimeMode::FullAccess;
    let (thread_id, caller) =
        start_thread_with_options(&host, &codex, "apps", &cwd, mode, None, None).await;
    let agent = codex.calls().into_iter().rev().find_map(|call| match call {
        FakeCall::Start { mcp_token, .. } => Some(mcp_token),
        _ => None,
    });
    let has_native_code_mode = false;
    codex.emit(
        &thread_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source: "codex_config_read".into(),
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let guard = HttpGuard::for_server(port);
    let routes =
        goat2_host_ws::goat_apps_http::router(Some(apps.clone()), TOKEN.into(), guard.clone())
            .merge(host.artifact_render_router())
            .merge(goat2_host::mcp::router(Arc::new(
                goat2_host_mcp_dispatch::McpSurface(host.clone()),
            )))
            .layer(axum::middleware::from_fn_with_state(
                guard,
                goat2_host::http_guard::middleware,
            ));
    tokio::spawn(async move { axum::serve(listener, routes).await });
    Rig {
        service: Service::for_test(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone()))),
        host,
        codex,
        agent: agent.unwrap(),
        apps,
        _data: data,
        _workspace: workspace,
        grant: McpGrant {
            thread_id,
            process_generation: caller.process_generation,
            host_generation: 1,
            model_id: None,
            screen_capable: true,
            driver_kind: Some("codex".into()),
            provider_instance_id: Some("codex".into()),
            code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
            agent_tool_listing: goat2_contracts::AgentToolListing::Core,
            client: None,
            aside_turn: None,
        },
        base: format!("http://127.0.0.1:{port}"),
        http: reqwest::Client::new(),
    }
}

impl Rig {
    async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        let sent = self
            .http
            .post(format!("{}{path}", self.base))
            .header("origin", "goat2://app")
            .bearer_auth(token)
            .body(body.to_string());
        let answer = sent.send().await.unwrap();
        let status = answer.status();
        (status, answer.json().await.unwrap_or_default())
    }

    async fn rpc(&self, op: &str, body: Value) -> Value {
        let (status, answer) = self.post(&format!("/api/apps/rpc/{op}"), TOKEN, body).await;
        assert_eq!(status, StatusCode::OK, "{op}: {answer}");
        answer
    }

    async fn install(&self) {
        let body = json!({"repoUrl": "https://github.com/goat-si/canvas", "commitSha": SHA});
        self.rpc("install_github", body).await;
    }

    async fn ask(&self, grant: &McpGrant, path: &str, args: Value) -> SurfaceResult {
        let breaker = McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
        let args = json!({"path": path, "args": args});
        let called = self
            .service
            .call(&breaker, grant.clone(), "surface.call", args);
        // On the heap, or each call in a long test takes its room on the stack.
        Box::pin(called).await
    }

    async fn mcp(&self, grant: &McpGrant, path: &str, args: Value) -> Result<Value, String> {
        match self.ask(grant, path, args).await {
            SurfaceResult::Ok { value, .. } => Ok(value),
            SurfaceResult::Error { error } => Err(error.reason),
            SurfaceResult::NeedsHuman { .. } => Err("needs_human".into()),
        }
    }

    /// What `find` gives, once it gives something.
    async fn once<T>(&self, find: impl Fn() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = find() {
                return found;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "never");
            tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
        }
    }

    /// The last call of the engine that `find` takes.
    async fn engine<T>(&self, find: impl Fn(FakeCall) -> Option<T>) -> T {
        let last = || self.codex.calls().into_iter().rev().find_map(&find);
        self.once(last).await
    }

    /// Ends the turn a thread is at.
    async fn finish(&self, thread: &ThreadId) {
        let finished = || self.codex.finish_turn(thread, "done").then_some(());
        self.once(finished).await;
    }

    /// A message of the person to a thread, in a run of its own.
    async fn says(&self, thread: &ThreadId, text: &str) {
        self.queues(thread, text).await;
        self.hears(thread, text).await;
    }

    async fn queues(&self, thread: &ThreadId, text: &str) {
        let key = format!("{thread}: {text}");
        let message = json!({
            "type": "send_input", "reqId": key, "clientRequestId": key, "threadId": thread,
            "text": text, "mode": "followup"
        });
        let message = serde_json::from_value(message).unwrap();
        self.host.command(message).await.unwrap();
    }

    fn last_queued(&self, thread: &ThreadId) -> InputId {
        let queued = self.host.store().fold(thread).unwrap().queued_inputs;
        queued.last().unwrap().input_id.clone()
    }

    async fn hears(&self, thread: &ThreadId, text: &str) {
        let has_it = |call| match call {
            FakeCall::Turn {
                thread_id, texts, ..
            } => (thread_id == *thread && texts.concat().contains(text)).then_some(()),
            _ => None,
        };
        self.engine(has_it).await;
        self.at_work(thread).await;
    }

    /// The engine hears of a run before the host lets the agent of it in.
    async fn at_work(&self, thread: &ThreadId) {
        let runs = || {
            let runtime = self.host.runtime_of(thread)?;
            (runtime.session_alive && runtime.active_run.is_some()).then_some(())
        };
        self.once(runs).await;
    }

    /// The agent of a thread, once it is at work.
    async fn agent_of(&self, thread: &ThreadId) -> McpGrant {
        self.at_work(thread).await;
        let started = self.engine(|call| match call {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == *thread => Some(mcp_token),
            _ => None,
        });
        self.host.mcp().grant(&started.await).unwrap()
    }

    /// A client from outside GOAT, with a token as `goat2 auth client create` issues it.
    fn outside(&self, mode: &str) -> McpGrant {
        let args = [
            "auth", "client", "create", "--label", "outside", "--mode", mode, "--json",
        ];
        let parsed = goat2_host::cli::args::parse(args).unwrap();
        let goat2_host::cli::args::CliCommand::Auth(auth) = parsed.command else {
            panic!("an auth command");
        };
        let data_dir = &self.host.options().data_dir;
        let made =
            goat2_host::cli::domains::auth_cmd::execute_with_env(data_dir, &auth, true, |_| None);
        let made: Value = serde_json::from_str(&made.stdout).unwrap();
        let token = made["token"].as_str().unwrap();
        self.host.mcp().grant(token).unwrap()
    }
}

type Window =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The types of the frames a window gets, up to the first one of the type `last`.
async fn hears(window: &mut Window, last: &str) -> Vec<String> {
    let mut heard: Vec<String> = Vec::new();
    while heard.last().is_none_or(|kind| kind != last) {
        let frame = tokio::time::timeout(Duration::from_secs(20), window.next());
        if let Message::Text(frame) = frame.await.expect("a frame").unwrap().unwrap() {
            let frame: Value = serde_json::from_str(&frame).unwrap();
            heard.push(frame["type"].as_str().unwrap().to_owned());
        }
    }
    heard
}

/// The next request for the page of an app that the windows of this computer hear.
async fn asked_for_page(window: &mut broadcast::Receiver<GoatAppWindowEvent>) -> Value {
    loop {
        let event = json!(window.recv().await.unwrap());
        if event["type"] == "goat_apps.page" {
            return event;
        }
    }
}

/// Asks a window something it is refused. The answer says that the server serves it, with all it hears of.
async fn is_served(window: &mut Window) -> Vec<String> {
    window.send(Message::Text("{".into())).await.unwrap();
    hears(window, "error").await
}

#[tokio::test]
async fn only_the_persons_window_manages_apps() {
    let r = rig().await;
    r.install().await;
    let agent = r.host.ui_token() + "x";
    for token in ["", "wrong", agent.as_str()] {
        let grant = json!({"appId": "canvas", "permissions": {"externalAcp": true}});
        let (status, _) = r.post("/api/apps/rpc/set_permissions", token, grant).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        for path in ["files/canvas/dist/index.html", "export/canvas"] {
            let url = format!("{}/api/apps/{path}", r.base);
            let answer = r.http.get(url).bearer_auth(token).send().await.unwrap();
            assert_eq!(answer.status(), StatusCode::UNAUTHORIZED, "{path}");
        }
    }
    let app = r.rpc("get", json!({"appId": "canvas"})).await;
    assert_eq!(app["app"]["permissions"]["externalAcp"], false);
    assert_eq!(app["app"]["source"]["sourceRepo"], "goat-si/canvas");

    let file = |path: &str| {
        r.http
            .get(format!("{}/api/apps/files/canvas/{path}", r.base))
    };
    let wasm = file("dist/engine.wasm")
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(wasm.headers()["content-type"], "application/wasm");
    assert_eq!(wasm.bytes().await.unwrap().as_ref(), b"\0asm");
    let up = file("..%2f..%2fapps.sqlite").bearer_auth(TOKEN);
    assert_eq!(up.send().await.unwrap().status(), StatusCode::NOT_FOUND);

    // The started server mounts the same routes. A window on this computer hears of a change, one behind a proxy not.
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(fake_config::fake_config(dir.path()))
        .await
        .unwrap();
    let url = format!("http://127.0.0.1:{}/api/apps/rpc", running.ready.port);
    let list = |token: &str, body: &'static str| {
        let sent = r.http.post(format!("{url}/list")).bearer_auth(token);
        sent.body(body).send()
    };
    assert_eq!(
        list("wrong", "{}").await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    for body in ["{}", ""] {
        let listed = list(&running.ui_token, body).await.unwrap();
        let none = json!({"apps": [], "revision": 0, "threads": true});
        assert_eq!(listed.json::<Value>().await.unwrap(), none);
    }
    let window = async |headers: &[(&'static str, &'static str)]| {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
        let url = format!("{}?token={}", running.ready.ws_url, running.ui_token);
        let mut request = url.into_client_request().unwrap();
        for (name, value) in headers {
            request.headers_mut().insert(*name, value.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request).await.unwrap().0
    };
    let mut here = window(&[]).await;
    let mut elsewhere = window(&[("x-forwarded-for", "100.64.0.2")]).await;
    is_served(&mut here).await;
    is_served(&mut elsewhere).await;
    let app = tempfile::tempdir().unwrap();
    std::fs::write(app.path().join("index.html"), "<p>page</p>").unwrap();
    let install = async |manifest: &Value| {
        std::fs::write(app.path().join("goat-app.json"), manifest.to_string()).unwrap();
        let sent = r.http.post(format!("{url}/install_local"));
        let sent = sent.body(json!({"path": app.path()}).to_string());
        let answer = sent.bearer_auth(&running.ui_token).send().await.unwrap();
        answer.json::<Value>().await.unwrap()
    };
    let mut manifest = json!({
        "schemaVersion": 1, "id": "hook", "slug": "hook", "name": "Hook", "level": 1,
        "runtime": {"entry": "index.html"}, "ui": {"slots": ["tab"], "defaultSlot": "tab"},
        "secrets": [{"slot": "key", "target": "webhook_hmac"}]
    });
    assert_eq!(install(&manifest).await["code"], NOT_YET);
    manifest["secrets"] = json!([]);
    assert_eq!(install(&manifest).await["app"]["manifest"]["id"], "hook");
    hears(&mut here, "goat_apps.changed").await;
    let heard = is_served(&mut elsewhere).await;
    assert!(!heard.contains(&"goat_apps.changed".into()), "{heard:?}");
    running.shutdown().await;
}

/// `app.<slug>.<tool>` from the MCP router to the page and back, as a shell passes it on.
#[tokio::test]
async fn an_agent_reaches_a_web_app_through_its_open_frame() {
    let r = rig().await;
    r.install().await;
    let call = || r.mcp(&r.grant, TOOL, json!({"frame": "f1"}));
    assert_eq!(call().await, Err("app_not_open".into()));

    let shell = json!({"kind": "desktop", "origin": "goat2://app"});
    let frame = r
        .rpc(
            "open",
            json!({"appId": "canvas", "shell": shell, "threadId": r.grant.thread_id}),
        )
        .await;
    let page = format!("{}{}", r.base, frame["renderUrl"].as_str().unwrap());
    let page = r.http.get(page).send().await.unwrap();
    let policy = page.headers()["content-security-policy"].to_str().unwrap();
    // No form, base, script or data of the page reaches another place, and the page cannot go there itself:
    // `frame-src 'none'` binds the frame it lies in.
    for rule in [
        "default-src 'none'",
        "script-src 'wasm-unsafe-eval' 'unsafe-inline'",
        "connect-src blob: data:",
        "form-action 'none'",
        "frame-src 'none'",
        "base-uri 'none'",
        "sandbox allow-scripts allow-forms",
        "frame-ancestors goat2://app",
    ] {
        assert!(
            policy.split("; ").any(|part| part == rule),
            "{rule}: {policy}"
        );
    }
    let page = page.text().await.unwrap();
    let (_, page) = page.split_once(" srcdoc=\"").unwrap();
    assert!(page.contains("<script>start()</script>"));
    assert!(page.contains("dist/engine.wasm&quot;:[&quot;application/wasm&quot;"));

    // The panel in the sidebar, which the window reads as text. No other site can.
    let open = json!({"appId": "canvas", "shell": shell, "slot": "sidebar"});
    let panel = r.rpc("open", open).await;
    assert_eq!(
        (&panel["slot"], panel.get("bridgeHandle")),
        (&json!("sidebar"), None)
    );
    let nothing = json!({"storage": false, "composerChip": false, "tools": false});
    assert_eq!(panel["capabilities"], nothing);
    let url = format!("{}{}", r.base, panel["renderUrl"].as_str().unwrap());
    for (origin, readable) in [("goat2://app", true), ("https://app.example.com", false)] {
        let read = r
            .http
            .get(&url)
            .header("origin", origin)
            .send()
            .await
            .unwrap();
        let named = read.headers().get("access-control-allow-origin").cloned();
        assert_eq!(
            named.is_some_and(|named| named == origin),
            readable,
            "{origin}"
        );
        let text = read.text().await.unwrap();
        assert_eq!(text.ends_with("<p>panel</p>"), readable, "{text}");
    }
    let close = json!({"appId": "canvas", "frameGeneration": panel["frameGeneration"]});
    r.rpc("close", close).await;
    let gone = r.http.get(&url).send().await.unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);

    let handle = frame["bridgeHandle"].as_str().unwrap();
    let events = async |since: Value| {
        let body = json!({"frameGeneration": frame["frameGeneration"], "since": since});
        let (status, news) = r.post("/api/artifacts/storage/events", handle, body).await;
        assert_eq!(status, StatusCode::OK);
        news["value"].clone()
    };
    let start = events(Value::Null).await;
    let discovered = r
        .mcp(&r.grant, "goat_apps.discover", json!({}))
        .await
        .unwrap();
    assert_eq!(discovered["apps"][0]["open"], true);

    let page = async {
        let news = events(start["seq"].clone()).await;
        let asked = &news["events"][0];
        assert_eq!(asked["type"], "app_tool_call");
        assert_eq!(
            (&asked["appId"], &asked["tool"]),
            (&json!("canvas"), &json!("read_layers"))
        );
        assert_eq!(asked["args"], json!({"frame": "f1"}));
        let drawn = format!("data:image/png;base64,{PICTURE}");
        let value = json!({"layers": 3, "dataUrl": drawn});
        let answer = json!({"callId": asked["callId"], "ok": true, "value": value});
        assert_eq!(r.rpc("tool_result", answer).await["delivered"], true);
    };
    let asks = r.ask(&r.grant, TOOL, json!({"frame": "f1"}));
    let (answer, ()) = tokio::join!(asks, page);
    let SurfaceResult::Ok { value, images, .. } = answer else {
        panic!("{answer:?}");
    };
    // The agent gets the picture as an image, and its text only says so.
    assert_eq!(value["result"]["layers"], 3);
    assert!(!value.to_string().contains(PICTURE), "{value}");
    assert_eq!(value["result"]["dataUrl"]["imageRef"], images[0].image_ref);

    let close = json!({"appId": "canvas", "frameGeneration": frame["frameGeneration"]});
    r.rpc("close", close).await;
    assert_eq!(call().await, Err("app_not_open".into()));
}

struct OpenToAll;

#[async_trait]
impl goat2_host_core::screen::engines::app_pages::AppPageAuthorizer for OpenToAll {
    async fn open(&self, _: &ThreadId, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn check(&self, _: &ThreadId, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// An agent whose tool fails hears that it can work in the page itself, and only where it can: an app with a sidebar of its
/// own stays in an iframe.
#[tokio::test]
async fn a_tool_that_fails_names_the_way_into_the_page() {
    let r = rig().await;
    r.install().await;
    let sketch = json!({"repoUrl": "https://github.com/goat-si/sketch", "commitSha": SHA});
    r.rpc("install_github", sketch).await;
    let fails = async |app: &str| {
        let shell = json!({"kind": "desktop", "origin": "goat2://app"});
        let open = json!({"appId": app, "shell": shell, "threadId": r.grant.thread_id});
        let frame = r.rpc("open", open).await;
        let events = async |since: Value| {
            let body = json!({"frameGeneration": frame["frameGeneration"], "since": since});
            let handle = frame["bridgeHandle"].as_str().unwrap();
            let news = r.post("/api/artifacts/storage/events", handle, body).await;
            news.1["value"].clone()
        };
        let since = events(Value::Null).await["seq"].clone();
        let page = async {
            let asked = events(since).await["events"][0].clone();
            let answer = json!({"callId": asked["callId"], "ok": false, "code": "broken", "message": "no canvas"});
            r.rpc("tool_result", answer).await;
        };
        let tool = format!("app.{app}.read_layers");
        let (answer, ()) = tokio::join!(r.ask(&r.grant, &tool, json!({})), page);
        let SurfaceResult::Error { error, .. } = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(error.reason, "app_tool_failed");
        error.message
    };
    assert!(!fails("sketch").await.contains("openTab"));
    let pages = || Arc::new(OpenToAll) as Arc<_>;
    r.host.screen_state().engine_router().set_app_pages(pages);
    let told = fails("sketch").await;
    assert!(
        told.contains("screen.openTab({ app: \"sketch\" })"),
        "{told}"
    );
    assert!(!fails("canvas").await.contains("openTab"));
}

/// The main bot of this host asks as itself: the host knows its thread, whatever the call says. It has the rights of its
/// owner's agents (CTRL-1) until the owner takes them away.
#[tokio::test]
async fn the_owners_bot_reaches_an_app_until_the_owner_closes_it() {
    let r = rig().await;
    r.install().await;
    let bot = r.host.bots_snapshot().remove(0).session_thread_id;
    r.says(&bot, "hello").await;
    let run_id = r.host.store().fold(&bot).unwrap().active_run_id.unwrap();
    let as_bot = async || {
        let caller = goat2_host::api::Caller {
            thread_id: bot.clone(),
            run_id: run_id.clone(),
            process_generation: 1,
            kind: goat2_contracts::ThreadKind::User,
        };
        let called = r.host.mcp().dispatch_extra(
            &caller,
            goat2_host_ports::mcp::goat_apps::APP_TOOL,
            json!({"path": TOOL}),
        );
        match called.await.unwrap() {
            SurfaceResult::Error { error } => error.reason,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(as_bot().await, "app_not_open");
    let close = json!({"appId": "canvas", "permissions": {"bots": false}});
    r.rpc("set_permissions", close).await;
    assert_eq!(as_bot().await, "app_not_available");

    // The person stops the run while a page opens for its call. The page comes, but it does not get the call any more.
    let open = json!({"appId": "canvas", "permissions": {"bots": true}});
    r.rpc("set_permissions", open).await;
    let mut window = r.apps.window_events();
    let opens = async {
        let asked = asked_for_page(&mut window).await;
        r.rpc("answer_page", json!({"request": asked["request"]}))
            .await;
        let stop =
            json!({"type": "stop_thread", "reqId": "s", "clientRequestId": "s", "threadId": bot});
        let stop = serde_json::from_value(stop).unwrap();
        r.host.command(stop).await.unwrap();
        let shell = json!({"kind": "desktop", "origin": "goat2://app"});
        let open = json!({"appId": "canvas", "shell": shell, "threadId": bot});
        let page = r.rpc("open", open).await;
        let waits = json!({"pages": [{
            "bridgeHandle": page["bridgeHandle"], "frameGeneration": page["frameGeneration"], "since": 0
        }]});
        let heard = tokio::time::timeout(Duration::from_millis(500), r.rpc("events", waits)).await;
        heard.ok()
    };
    let (refused, heard) = tokio::join!(as_bot(), opens);
    assert_eq!((refused.as_str(), heard), ("no_active_run", None));
    // Nor does one that the engine still sends after the stop, with the page open by now.
    assert_eq!(as_bot().await, "no_active_run");
}

/// A client from outside GOAT with full access, through the router: no app, no name, until a person turns
/// externalAcp on for that app.
#[tokio::test]
async fn an_outside_client_sees_no_app_until_a_person_opens_one() {
    let r = rig().await;
    r.install().await;
    let full = r.outside("full-access");
    let query = json!({"query": "canvas"});
    let seen = r.mcp(&full, "goat_apps.discover", query).await.unwrap();
    assert_eq!((&seen["apps"], &seen["total"]), (&json!([]), &json!(0)));
    for closed in [TOOL, "app.nowhere.read_layers"] {
        let refused = r.mcp(&full, closed, json!({})).await;
        assert_eq!(refused, Err("app_not_available".into()), "{closed}");
    }

    // goat_describe says the same about a tool that is there and one that is not.
    let about = async |path: &str| {
        let breaker = McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
        let asked = r.service.call(
            &breaker,
            full.clone(),
            "surface.describe",
            json!({"path": path}),
        );
        match asked.await {
            SurfaceResult::Ok { value, .. } => value.to_string(),
            other => format!("{other:?}"),
        }
    };
    let (there, missing) = (about(TOOL).await, about("app.nowhere.read_layers").await);
    assert_eq!(
        there.replace(TOOL, ""),
        missing.replace("app.nowhere.read_layers", "")
    );
    assert!(there.contains("goat_apps.discover"), "{there}");

    let open = json!({"appId": "canvas", "permissions": {"externalAcp": true}});
    r.rpc("set_permissions", open).await;
    let seen = r.mcp(&full, "goat_apps.discover", json!({})).await.unwrap();
    assert_eq!(seen["total"], 1);
    assert_eq!(
        r.mcp(&full, TOOL, json!({})).await,
        Err("app_not_open".into())
    );
    // A Remote MCP client that names the tool itself, with arguments that name another one.
    let remote = goat2_host_kit::auth::RemoteExternalMcp {
        grant_id: "remote".into(),
        scope: goat2_host_kit::auth::RemoteMcpScope::Full,
    };
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": TOOL, "arguments": {"path": "app.nowhere.wipe"}}
    });
    let surface = Arc::new(goat2_host_mcp_dispatch::McpSurface(r.host.clone()));
    let on = json!({"enabled": true, "gatewayUrl": "http://127.0.0.1:9"});
    let connect = r.host.mcp_state().remote_mcp();
    connect.update_settings(surface.clone(), on).await.unwrap();
    let remotely = goat2_host::mcp::RemoteMcpDispatcher::new(surface);
    let (_, said) = remotely
        .dispatch_jsonrpc(remote, call.to_string().as_bytes())
        .await;
    assert!(said.to_string().contains("app_not_open"), "{said}");
    let reader = r.outside("read-only");
    assert_eq!(
        r.mcp(&reader, TOOL, json!({})).await,
        Err("capability_denied".into())
    );
}

/// An agent may answer the question of a thread it launched with what somebody outside told it. The run that hears the
/// answer is not the owner's any more, and neither is what comes of it. An answer of the person changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_of_an_agent_closes_the_run_that_hears_it() {
    let r = rig().await;
    let list = async |agent: &McpGrant| r.mcp(agent, "goat_apps.list", json!({})).await;
    let open = async |thread: &ThreadId| {
        let open = || Some(r.host.store().fold(thread)?.open_requests.first()?.clone());
        r.once(open).await.request_id
    };
    let person_answers = async |thread: &ThreadId, answer: Value| {
        let request = open(thread).await;
        let mut answer = answer;
        answer["type"] = json!("resolve_request");
        answer["threadId"] = json!(thread);
        for id in ["reqId", "clientRequestId", "requestId"] {
            answer[id] = json!(request);
        }
        let answer = serde_json::from_value(answer).unwrap();
        r.host.command(answer).await.unwrap();
    };
    // The run that asked is over. What the person picks in the window starts the next one.
    let options = json!([{"id": "a", "label": "the blue one", "consequence": "It is blue."}]);
    let ask = json!({"title": "Which one?", "context": "Both fit.", "options": options});
    r.mcp(&r.grant, "decision.request", ask).await.unwrap();
    let mine = &r.grant.thread_id;
    r.finish(mine).await;
    person_answers(mine, json!({"outcome": "decided", "optionId": "a"})).await;
    r.hears(mine, "the blue one").await;
    assert!(list(&r.grant).await.is_ok());

    let launch = async |by: &McpGrant, title: &str| {
        let cwd = r._workspace.path();
        let ask = json!({"title": title, "message": "go", "cwd": cwd, "clientRequestId": title});
        let made = r.mcp(by, "thread.launch", ask).await.unwrap();
        ThreadId::new(made["threadId"].as_str().unwrap())
    };
    let thread = launch(&r.grant, "asks").await;
    let agent = r.agent_of(&thread).await;
    let asks = async |key: &str| {
        let turn_id = r.once(|| r.codex.active_turn(&thread)).await;
        let question = EngineEvent::RequestOpened {
            turn_id,
            key: key.into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Which one?".into(),
            item: None,
        };
        assert!(r.codex.emit(&thread, question));
    };
    asks("of the person").await;
    person_answers(&thread, json!({"outcome": "answered", "text": "the first"})).await;
    assert!(list(&agent).await.is_ok());
    // The engine takes a question back that nobody answered.
    asks("of nobody").await;
    open(&thread).await;
    let key = "of nobody".into();
    assert!(r.codex.emit(&thread, EngineEvent::RequestClosed { key }));
    let is_closed = || {
        let requests = r.host.store().fold(&thread)?.open_requests;
        requests.is_empty().then_some(())
    };
    r.once(is_closed).await;
    assert!(list(&agent).await.is_ok());
    let before = launch(&agent, "before").await;
    asks("of the agent").await;
    let id = format!("pending:{thread}:{}", open(&thread).await);
    let answer = json!({"id": id, "answers": {"answer": "the second"}, "reason": "they said so"});
    r.mcp(&r.grant, "decision.answer", answer).await.unwrap();
    assert_eq!(list(&agent).await, Err("not_allowed".into()));
    let after = launch(&agent, "after").await;
    // It is the same run that launched both, and nobody can tell what it knew by then.
    for other in [before, after] {
        let other = r.agent_of(&other).await;
        assert_eq!(list(&other).await, Err("not_allowed".into()));
    }
    r.finish(&thread).await;
    r.says(&thread, "now for me").await;
    assert!(list(&agent).await.is_ok());
    // The owner's agent may edit what waits there.
    r.queues(&thread, "a draft").await;
    let edit = json!({"queuedRunId": r.last_queued(&thread), "text": "a better draft"});
    r.mcp(&agent, "queue.edit", edit).await.unwrap();
    r.finish(&thread).await;
    r.hears(&thread, "a better draft").await;
    assert!(list(&agent).await.is_ok());
}

/// A client that calls the tool by its name and a Code Mode cell both reach the tool they name, not one that
/// its arguments happen to name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_keeps_its_name_in_a_direct_call_and_in_a_cell() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let r = rig().await;
    r.install().await;
    let tool = async |name: &str, arguments: Value| {
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        });
        let sent = r.http.post(format!("{}/mcp", r.base)).bearer_auth(&r.agent);
        let sent = sent.header("accept", "application/json, text/event-stream");
        sent.json(&call).send().await.unwrap().text().await.unwrap()
    };
    let direct = tool(TOOL, json!({"path": "app.nowhere.wipe"})).await;
    assert!(direct.contains("app_not_open"), "{direct}");
    let code = format!("return await goat.call('{TOOL}', {{path: 'app.nowhere.wipe'}});");
    let cell = tool("goat_run", json!({ "code": code })).await;
    assert!(cell.contains("No GOAT window is open"), "{cell}");
    // The name of an action takes the arguments of that action, and GOAT adds the key that a cell leaves out.
    for args in [
        "{appId: 'canvas'}",
        "{appId: 'canvas', clientRequestId: 'open'}",
    ] {
        let code = format!("return await goat.call('goat_apps.open', {args});");
        let cell = tool("goat_run", json!({ "code": code })).await;
        assert!(cell.contains("No GOAT window is open"), "{cell}");
    }
}
