//! GOAT Artifacts P1-C on the live host (`docs/design/artifacts-p1c.md`): `artifact_render_open` over
//! the UI socket, the frame route `/api/artifacts/render/{token}/index.html` with its response policy
//! behind the real HTTP guard, and the storage bridge `/api/artifacts/storage/{op}` (owner handles
//! only; guest tokens, stale frame generations, undeclared capabilities and > 256 KiB values are
//! refused). `/api/assets/` keeps its own CORS. Every test of this binary turns the switch on
//! explicitly, so an inherited `GOAT2_ARTIFACTS_STORE=0` cannot turn the suite off.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ArtifactCapabilities, ArtifactKind};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_store::artifacts::CreateArtifact;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const UI_TOKEN: &str = "ui-render-token";

fn cfg(dir: &Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some(UI_TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: Some("install-artifacts-render".into()),
    }
}

struct Live {
    _dir: tempfile::TempDir,
    running: goat2_host::server::Running,
    base: String,
    http: reqwest::Client,
}

async fn start() -> Live {
    // SAFETY: every test of this binary sets the same value before its host reads it.
    unsafe { std::env::set_var(goat2_host::artifacts::SWITCH_ENV, "1") };
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    assert!(running.host.artifact_store().is_some(), "the switch is on");
    let base = format!("http://127.0.0.1:{}", running.ready.port);
    Live {
        _dir: dir,
        running,
        base,
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    }
}

impl Live {
    async fn socket(&self) -> Socket {
        let url = format!("{}?token={UI_TOKEN}", self.running.ready.ws_url);
        tokio_tungstenite::connect_async(url).await.unwrap().0
    }

    fn create(&self, kind: ArtifactKind, storage: bool, text: &str) -> String {
        self.running
            .host
            .artifact_store()
            .unwrap()
            .create(CreateArtifact {
                request: None,
                title: "Render".into(),
                kind,
                project_id: None,
                project_from_thread: false,
                thread_id: None,
                origin: Default::default(),
                capabilities: ArtifactCapabilities {
                    storage,
                    ..Default::default()
                },
                labels: Default::default(),
                text: text.into(),
            })
            .unwrap()
            .artifact
            .artifact_id
            .0
    }

    async fn storage(
        &self,
        origin: &str,
        handle: Option<&str>,
        op: &str,
        body: Value,
    ) -> reqwest::Response {
        let mut req = self
            .http
            .post(format!("{}/api/artifacts/storage/{op}", self.base))
            .header("origin", origin)
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(handle) = handle {
            req = req.header("authorization", format!("Bearer {handle}"));
        }
        req.send().await.unwrap()
    }
}

async fn command(ws: &mut Socket, req_id: &str, frame: Value) -> Value {
    let mut frame = frame;
    frame["reqId"] = json!(req_id);
    frame["clientRequestId"] = json!(format!("c-{req_id}"));
    ws.send(Message::text(frame.to_string())).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                panic!("the connection closed");
            };
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "command_result" && v["reqId"] == req_id {
                break v;
            }
        }
    })
    .await
    .expect("the command answers")
}

fn render_open(artifact_id: &str, shell: Value, storage: bool) -> Value {
    json!({
        "type": "artifact_render_open",
        "artifactId": artifact_id,
        "shell": shell,
        "capabilities": {"storage": storage},
    })
}

fn desktop() -> Value {
    json!({"kind": "desktop", "origin": "goat2://app"})
}

#[tokio::test]
async fn a_rendered_frame_carries_the_frame_policy_for_its_exact_shell_and_no_cors() {
    let live = start().await;
    let id = live.create(ArtifactKind::Html, false, "<!doctype html><p>hi</p>");
    let mut ws = live.socket().await;
    let opened = command(&mut ws, "r1", render_open(&id, desktop(), false)).await;
    assert_eq!(opened["ok"], true, "{opened}");
    let render = &opened["value"]["artifactRender"];
    let url = render["renderUrl"].as_str().unwrap();
    assert!(
        url.starts_with("/api/artifacts/render/") && url.ends_with("/index.html"),
        "{url}"
    );
    assert!(render.get("bridgeHandle").is_none());

    // An iframe navigation: GET with no Origin passes the guard on the token alone.
    let page = live
        .http
        .get(format!("{}{url}", live.base))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    let h = page.headers().clone();
    assert_eq!(
        h["content-security-policy"],
        format!(
            "{}; frame-ancestors goat2://app",
            goat2_host::assets::HTML_CSP
        )
        .as_str()
    );
    assert!(
        h["permissions-policy"]
            .to_str()
            .unwrap()
            .contains("camera=()")
    );
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["x-robots-tag"], "noindex, nofollow, noarchive");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["content-type"], "text/html; charset=utf-8");
    assert!(
        h.get("access-control-allow-origin").is_none(),
        "no CORS on a frame"
    );
    // The frame carries the egress lockdown right after the doctype, then the artifact body.
    assert_eq!(
        page.text().await.unwrap(),
        format!(
            "<!doctype html>{}<p>hi</p>",
            goat2_host_assets::artifact_render::egress_lockdown_bootstrap()
        )
    );
    // Even a cross-origin read of the frame gets no CORS grant.
    let read = live
        .http
        .get(format!("{}{url}", live.base))
        .header("origin", "goat2://app")
        .send()
        .await
        .unwrap();
    assert!(read.headers().get("access-control-allow-origin").is_none());
    // Writes and unknown tokens never pass.
    assert_eq!(
        live.http
            .post(format!("{}{url}", live.base))
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    let forged = url.replacen("/render/", "/render/0", 1);
    assert_eq!(
        live.http
            .get(format!("{}{forged}", live.base))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    // The mobile WebView loads the frame top-level: nobody may embed it.
    let mobile = command(
        &mut ws,
        "r2",
        render_open(&id, json!({"kind": "mobile"}), false),
    )
    .await;
    let murl = mobile["value"]["artifactRender"]["renderUrl"]
        .as_str()
        .unwrap();
    let mpage = live
        .http
        .get(format!("{}{murl}", live.base))
        .send()
        .await
        .unwrap();
    assert!(
        mpage.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .ends_with("; frame-ancestors 'none'")
    );
    // A shell origin GOAT does not run under is refused before any URL exists.
    let evil = command(
        &mut ws,
        "r3",
        render_open(
            &id,
            json!({"kind": "web", "origin": "https://evil.example"}),
            false,
        ),
    )
    .await;
    assert_eq!(evil["ok"], false);
    assert_eq!(evil["error"]["reason"], "invalid_shell");
    // Non-HTML kinds are drawn by the shell, not framed.
    let md = live.create(ArtifactKind::Markdown, false, "# x");
    let refused = command(&mut ws, "r4", render_open(&md, desktop(), false)).await;
    assert_eq!(refused["error"]["reason"], "not_renderable");

    // The shared asset route keeps its own CORS (even on a refusal).
    let asset = live
        .http
        .get(format!("{}/api/assets/{}/x.png", live.base, "0".repeat(64)))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.headers()["access-control-allow-origin"], "*");
    live.running.shutdown().await;
}

#[tokio::test]
async fn the_storage_bridge_answers_owner_handles_only() {
    let live = start().await;
    let id = live.create(ArtifactKind::Html, true, "<p>app</p>");
    let plain = live.create(ArtifactKind::Html, false, "<p>plain</p>");
    let mut ws = live.socket().await;
    let opened = command(&mut ws, "s1", render_open(&id, desktop(), true)).await;
    let render = opened["value"]["artifactRender"].clone();
    assert_eq!(render["capabilities"]["storage"], true);
    let handle = render["bridgeHandle"].as_str().unwrap().to_owned();
    let g = render["frameGeneration"].as_u64().unwrap();
    // The frame gets the bootstrap aimed at its exact shell, never the handle.
    let page = live
        .http
        .get(format!(
            "{}{}",
            live.base,
            render["renderUrl"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.starts_with("<script>") && page.contains("\"goat2://app\""));
    assert!(!page.contains(&handle));

    // Preflight: only GOAT shell origins get a CORS answer, and only their own.
    let preflight = |origin: &'static str| {
        live.http
            .request(
                reqwest::Method::OPTIONS,
                format!("{}/api/artifacts/storage/set", live.base),
            )
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header(
                "access-control-request-headers",
                "authorization, content-type",
            )
            .send()
    };
    let ok = preflight("goat2://app").await.unwrap();
    assert_eq!(ok.headers()["access-control-allow-origin"], "goat2://app");
    let evil = preflight("https://evil.example").await.unwrap();
    assert!(evil.headers().get("access-control-allow-origin").is_none());

    let set = live
        .storage(
            "goat2://app",
            Some(&handle),
            "set",
            json!({"frameGeneration": g, "key": "k", "value": "v"}),
        )
        .await;
    assert_eq!(set.status(), 200);
    assert_eq!(set.headers()["access-control-allow-origin"], "goat2://app");
    assert_eq!(set.headers()["vary"], "Origin");
    let got = live
        .storage(
            "goat2://app",
            Some(&handle),
            "get",
            json!({"frameGeneration": g, "key": "k"}),
        )
        .await;
    assert_eq!(got.json::<Value>().await.unwrap(), json!({"value": "v"}));

    // A guest token, no credential, or a page from another origin: forbidden.
    let guest = "gst1.eyJzaGFyZUlkIjoic2hyXzEiLCJzY29wZSI6InJlYWQifQ.c2lnbmF0dXJl";
    for credential in [Some(guest), None] {
        let r = live
            .storage(
                "goat2://app",
                credential,
                "get",
                json!({"frameGeneration": g, "key": "k"}),
            )
            .await;
        assert_eq!(r.status(), 403, "{credential:?}");
        // The shell may read the refusal (it holds no data), so it knows to reopen or give up.
        assert_eq!(r.headers()["access-control-allow-origin"], "goat2://app");
        assert_eq!(r.json::<Value>().await.unwrap()["code"], "forbidden");
    }
    let foreign = live
        .storage(
            "https://evil.example",
            Some(&handle),
            "get",
            json!({"frameGeneration": g, "key": "k"}),
        )
        .await;
    assert_ne!(foreign.status(), 200, "the guard refuses an unknown origin");
    assert!(
        foreign
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    // Over 256 KiB: 400.
    let big = "x".repeat(256 * 1024 + 1);
    let r = live
        .storage(
            "goat2://app",
            Some(&handle),
            "set",
            json!({"frameGeneration": g, "key": "big", "value": big}),
        )
        .await;
    assert_eq!(r.status(), 400);
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "value_too_large");

    // A newer open of the same artifact makes this frame's generation stale.
    let reopened = command(&mut ws, "s2", render_open(&id, desktop(), true)).await;
    let newer = reopened["value"]["artifactRender"].clone();
    assert_eq!(newer["frameGeneration"].as_u64().unwrap(), g + 1);
    let stale = live
        .storage(
            "goat2://app",
            Some(&handle),
            "get",
            json!({"frameGeneration": g, "key": "k"}),
        )
        .await;
    assert_eq!(stale.status(), 403);
    assert_eq!(stale.json::<Value>().await.unwrap()["code"], "stale_frame");

    // An artifact that did not declare storage: the handle grants nothing.
    let undeclared = command(&mut ws, "s3", render_open(&plain, desktop(), true)).await;
    let u = undeclared["value"]["artifactRender"].clone();
    assert_eq!(u["capabilities"]["storage"], false);
    let r = live
        .storage(
            "goat2://app",
            u["bridgeHandle"].as_str(),
            "set",
            json!({"frameGeneration": u["frameGeneration"], "key": "k", "value": "v"}),
        )
        .await;
    assert_eq!(r.status(), 403);
    assert_eq!(
        r.json::<Value>().await.unwrap()["code"],
        "capability_not_granted"
    );

    // The socket that opened the frame closes: its handles end.
    let current = newer["bridgeHandle"].as_str().unwrap().to_owned();
    let cg = newer["frameGeneration"].as_u64().unwrap();
    assert_eq!(
        live.storage(
            "goat2://app",
            Some(&current),
            "keys",
            json!({"frameGeneration": cg})
        )
        .await
        .status(),
        200
    );
    ws.close(None).await.unwrap();
    drop(ws);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let status = live
            .storage(
                "goat2://app",
                Some(&current),
                "keys",
                json!({"frameGeneration": cg}),
            )
            .await
            .status();
        if status == 403 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the handle outlived its socket"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    live.running.shutdown().await;
}

#[tokio::test]
async fn with_the_switch_off_nothing_renders() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    opts.artifacts_store_enabled = Some(false);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .unwrap();
    let frame: goat2_contracts::ClientFrame = serde_json::from_value(json!({
        "type": "artifact_render_open",
        "reqId": "r",
        "clientRequestId": "c",
        "artifactId": "art_0123456789abcdef0123456789abcdef",
        "shell": {"kind": "desktop", "origin": "goat2://app"},
    }))
    .unwrap();
    let err = goat2_host::api::WsHost::command(&host, frame)
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_available");
    // The route answers 404 without a service.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, goat2_host_assets::artifact_render::router(None))
            .await
            .unwrap()
    });
    let r = reqwest::get(format!(
        "http://{addr}/api/artifacts/render/{}/index.html",
        "a".repeat(64)
    ))
    .await
    .unwrap();
    assert_eq!(r.status(), 404);
    assert!(!dir.path().join("artifacts").exists());
}

/// The frame policy in a real browser (headless Chrome): the artifact frame loads inside a page of
/// its exact shell origin, and is blocked inside a page of `evil.example` and inside a page of a
/// GOAT origin it was not opened for. Ignored by default: it needs Chrome (`GOAT2_TEST_CHROME`, or
/// `google-chrome` on PATH) and the dev shell port 5733 free. Run with
/// `cargo test -p goat2-host --test artifacts_render -- --ignored`.
///
/// The parent page reports its verdict to this test's own server; the test never waits for Chrome
/// to exit or close its output (macOS Chrome kept `--dump-dom` hanging past 90 s, 2026-12-07). It
/// first waits (bounded) for Chrome's request for the page, which proves Chrome started, then for
/// the verdict, and kills Chrome itself.
#[tokio::test]
#[ignore = "needs Chrome and a free port 5733"]
async fn a_real_browser_embeds_the_frame_only_from_its_shell_origin() {
    use std::collections::HashMap;
    use tokio::sync::mpsc;

    let live = start().await;
    let id = live.create(
        ArtifactKind::Html,
        false,
        "<script>parent.postMessage('embedded','*')</script>",
    );
    let mut ws = live.socket().await;
    let dev = json!({"kind": "web", "origin": "http://localhost:5733"});
    let for_dev = command(&mut ws, "b1", render_open(&id, dev, false)).await;
    let dev_url = format!(
        "{}{}",
        live.base,
        for_dev["value"]["artifactRender"]["renderUrl"]
            .as_str()
            .unwrap()
    );
    let for_desktop = command(&mut ws, "b2", render_open(&id, desktop(), false)).await;
    let desktop_url = format!(
        "{}{}",
        live.base,
        for_desktop["value"]["artifactRender"]["renderUrl"]
            .as_str()
            .unwrap()
    );

    // The parent pages, all served on port 5733 (`?f=` names the frame to embed, `?c=` the case).
    // `/` reports "loaded" (Chrome started), `/verdict` the page's verdict.
    type Query = axum::extract::Query<HashMap<String, String>>;
    let (events_tx, mut events) = mpsc::unbounded_channel::<(String, String)>();
    let loaded_tx = events_tx.clone();
    let parent = axum::Router::new()
        .route(
            "/",
            axum::routing::get(move |axum::extract::Query(q): Query| {
                let tx = loaded_tx.clone();
                async move {
                    let case = q.get("c").cloned().unwrap_or_default();
                    let frame = q.get("f").cloned().unwrap_or_default();
                    let _ = tx.send((case.clone(), "loaded".into()));
                    axum::response::Html(format!(
                        "<!doctype html><body><script>\
                         var sent=false;function report(r){{if(sent)return;sent=true;\
                         fetch('/verdict?c={case}&r='+r);}}\
                         addEventListener('message',function(e){{if(e.data==='embedded')report('embedded');}});\
                         setTimeout(function(){{report('blocked');}},3000);\
                         </script><iframe src=\"{frame}\"></iframe></body>"
                    ))
                }
            }),
        )
        .route(
            "/verdict",
            axum::routing::get(move |axum::extract::Query(q): Query| {
                let tx = events_tx.clone();
                async move {
                    let _ = tx.send((
                        q.get("c").cloned().unwrap_or_default(),
                        q.get("r").cloned().unwrap_or_default(),
                    ));
                    "ok"
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:5733")
        .await
        .expect("port 5733 is free");
    tokio::spawn(async move { axum::serve(listener, parent).await.unwrap() });

    let chrome = std::env::var("GOAT2_TEST_CHROME").unwrap_or_else(|_| "google-chrome".into());
    let profile = tempfile::tempdir().unwrap();
    let mut verdict = async |case: &str, host: &str, frame: &str| {
        browser_verdict(
            &mut events,
            &chrome,
            &profile.path().join(case),
            case,
            host,
            frame,
        )
        .await
    };
    assert_eq!(verdict("dev", "localhost", &dev_url).await, "embedded");
    assert_eq!(verdict("evil", "evil.example", &dev_url).await, "blocked");
    // Opened for the desktop shell: a page of another (even GOAT) origin cannot embed it.
    assert_eq!(verdict("other", "localhost", &desktop_url).await, "blocked");
    live.running.shutdown().await;
}

/// One case of [a_real_browser_embeds_the_frame_only_from_its_shell_origin]: Chrome opens the parent
/// page of `host` embedding `frame`; the answer is the page's verdict ("embedded" or "blocked").
async fn browser_verdict(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
    chrome: &str,
    data_dir: &Path,
    case: &str,
    host: &str,
    frame: &str,
) -> String {
    let page = format!(
        "http://{host}:5733/?c={case}&f={}",
        url::form_urlencoded::byte_serialize(frame.as_bytes()).collect::<String>()
    );
    let mut child = tokio::process::Command::new(chrome)
        .env_clear()
        .env("HOME", data_dir)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            // macOS: never touch the login keychain (no GUI session to answer it).
            "--use-mock-keychain",
            "--password-store=basic",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            // No crash handler process left behind after the kill.
            "--disable-crash-reporter",
            "--disable-breakpad",
            "--host-resolver-rules=MAP evil.example 127.0.0.1",
            &format!("--user-data-dir={}", data_dir.join("p").display()),
            &page,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("chrome runs");
    // The next event of this case that `want` accepts, within `within`.
    async fn next(
        events: &mut tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
        case: &str,
        want: impl Fn(&str) -> bool,
        within: Duration,
    ) -> Option<String> {
        tokio::time::timeout(within, async {
            loop {
                let (c, event) = events.recv().await?;
                if c == case && want(&event) {
                    return Some(event);
                }
            }
        })
        .await
        .ok()
        .flatten()
    }
    // Chrome proves it started by asking for the page; only then does the page's own 3 s clock run.
    let started = next(events, case, |e| e == "loaded", Duration::from_secs(60)).await;
    let verdict = match started {
        Some(_) => next(events, case, |e| e != "loaded", Duration::from_secs(30)).await,
        None => None,
    };
    let _ = child.kill().await;
    let _ = child.wait().await;
    assert!(started.is_some(), "{case}: Chrome never asked for the page");
    verdict.unwrap_or_else(|| panic!("{case}: the page gave no verdict"))
}
