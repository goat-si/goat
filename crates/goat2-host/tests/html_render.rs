//! P3-R html.render: the MCP path that publishes a page into the calling thread, kept through the
//! asset service (crates/goat2-host/src/html_render, v1 apps/server/src/htmlRender/HtmlRender.ts and
//! apps/server/src/mcp/toolkits/html/handlers.ts @916b5ccc1b2).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadId, ThreadKind};
use goat2_host::api::{Caller, HtmlListArgs, HtmlRenderArgs, McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::html_render::BOOTSTRAP;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_assets::artifact_render::egress_lockdown_bootstrap;
use serde_json::{Value, json};

struct Fixture {
    host: Host,
    fake: FakeEngine,
    dir: tempfile::TempDir,
    /// Files the agent points at, outside the host's data folder.
    files: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        Self {
            host,
            fake,
            dir,
            files: tempfile::tempdir().unwrap(),
        }
    }

    /// A user thread with a running turn, as an agent calling GOAT's MCP sees it.
    async fn thread(&self, key: &str, runtime_mode: Option<RuntimeMode>) -> ThreadId {
        self.host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.into(),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode,
                cwd: Some("/tmp".into()),
                text: Some("go".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
    }

    fn token(&self, id: &ThreadId) -> String {
        self.fake
            .calls()
            .into_iter()
            .rev()
            .find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if &thread_id == id => Some(mcp_token),
                _ => None,
            })
            .expect("engine started")
    }

    async fn caller(&self, id: &ThreadId) -> Caller {
        let start = Instant::now();
        loop {
            if self
                .fake
                .calls()
                .iter()
                .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == id))
            {
                let grant = self.host.mcp().grant(&self.token(id)).expect("token valid");
                match self.host.mcp().caller(&grant).await {
                    Ok(caller) => return caller,
                    Err(err) if start.elapsed() > Duration::from_secs(10) => {
                        panic!("no active run: {err:?}")
                    }
                    Err(_) => {}
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "engine never started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn render(&self, caller: &Caller, args: Value) -> Value {
        let args: HtmlRenderArgs = serde_json::from_value(args).unwrap();
        serde_json::to_value(self.host.mcp().html_render(caller, args).await).unwrap()
    }

    fn page(&self, thread: &ThreadId, result: &Value) -> String {
        let id = result["value"]["htmlRender"]["attachmentId"]
            .as_str()
            .unwrap_or_else(|| panic!("not published: {result}"));
        let (bytes, mime) = self
            .host
            .assets()
            .unwrap()
            .read_thread_blob(thread, id)
            .unwrap();
        assert_eq!(mime, "text/html");
        String::from_utf8(bytes).unwrap()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.files.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_string()
    }
}

fn refusal(result: &Value) -> (&str, &str, &str) {
    assert_eq!(result["status"], "error", "{result}");
    (
        result["error"]["code"].as_str().unwrap(),
        result["error"]["reason"].as_str().unwrap(),
        result["error"]["message"].as_str().unwrap(),
    )
}

const META: &str = r#"<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta http-equiv="x-dns-prefetch-control" content="off">"#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";

#[tokio::test]
async fn html_list_reports_live_pages_in_only_the_calling_thread() {
    let f = Fixture::new().await;
    let first = f.thread("list-first", None).await;
    let second = f.thread("list-second", None).await;
    let a = f.caller(&first).await;
    let b = f.caller(&second).await;
    let list = |caller: &Caller, args| {
        let host = f.host.clone();
        let caller = caller.clone();
        async move {
            serde_json::to_value(host.mcp().html_list(&caller, args).await).unwrap()["value"]
                .clone()
        }
    };
    assert_eq!(
        list(&a, HtmlListArgs::default()).await,
        json!({"pages": [], "nextCursor": null})
    );
    let one = f
        .render(
            &a,
            json!({"html":"<html>one</html>","title":"one","height":100}),
        )
        .await;
    let two = f
        .render(
            &a,
            json!({"html":"<html>two different</html>","title":"two","height":100}),
        )
        .await;
    f.render(
        &b,
        json!({"html":"<html>private</html>","title":"private","height":100}),
    )
    .await;
    let mut ids = [
        one["value"]["htmlRender"]["attachmentId"].as_str().unwrap(),
        two["value"]["htmlRender"]["attachmentId"].as_str().unwrap(),
    ];
    ids.sort();
    let all = list(&a, HtmlListArgs::default()).await;
    assert_eq!(all["nextCursor"], Value::Null);
    let pages = all["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 2);
    for (page, id) in pages.iter().zip(ids) {
        assert_eq!(page["attachmentId"], id);
        let metadata = std::fs::metadata(page["path"].as_str().unwrap()).unwrap();
        assert_eq!(page["sizeBytes"], metadata.len());
        assert!(page["modifiedAt"].as_str().is_some());
    }
    let page1 = list(
        &a,
        HtmlListArgs {
            cursor: None,
            limit: Some(1),
        },
    )
    .await;
    assert_eq!(page1["pages"], json!([pages[0]]));
    assert_eq!(page1["nextCursor"], ids[0]);
    let page2 = list(
        &a,
        HtmlListArgs {
            cursor: Some(ids[0].into()),
            limit: Some(1),
        },
    )
    .await;
    assert_eq!(page2["pages"], json!([pages[1]]));
    assert_eq!(page2["nextCursor"], Value::Null);
    assert_eq!(
        list(&b, HtmlListArgs::default()).await["pages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    std::fs::remove_file(pages[0]["path"].as_str().unwrap()).unwrap();
    assert_eq!(
        list(&a, HtmlListArgs::default()).await["pages"],
        json!([pages[1]])
    );
}

#[tokio::test]
async fn inline_html_is_kept_with_the_bootstrap_after_head_and_answers_a_reference() {
    let f = Fixture::new().await;
    let thread = f.thread("inline", None).await;
    let me = f.caller(&thread).await;
    let html =
        "<!doctype html><html><head><title>Build</title></head><body><p>ok</p></body></html>";
    let out = f
        .render(
            &me,
            json!({"html": html, "title": "  Build times \n", "height": 5}),
        )
        .await;
    assert_eq!(out["status"], "ok", "{out}");
    let reference = &out["value"]["htmlRender"];
    let id = reference["attachmentId"].as_str().unwrap();
    assert!(id.starts_with("html-") && id.len() == 21, "{id}");
    assert_eq!(reference["title"], "Build times");
    assert_eq!(reference["height"], 80, "clamped up to 80");
    assert_eq!(
        reference.as_object().unwrap().len(),
        3,
        "no measured heights"
    );
    assert_eq!(
        out["value"]["message"],
        "Shown to the reader above your reply. Don't mention or describe the page; reply with only what it doesn't already say."
    );
    assert_eq!(
        f.page(&thread, &out),
        format!(
            "<!doctype html>{}<html><head>{META}{BOOTSTRAP}<title>Build</title></head><body><p>ok</p></body></html>",
            egress_lockdown_bootstrap()
        )
    );
    // The kept page is what the app's frame is served: a URL the asset route answers.
    let url = f
        .host
        .assets()
        .unwrap()
        .mint(goat2_host::assets::AssetSource::ThreadBlob {
            thread_id: thread.clone(),
            attachment_id: id.into(),
        })
        .unwrap();
    assert!(
        url.relative_url.ends_with(&format!("/{id}.html")),
        "{url:?}"
    );

    // A title of spaces becomes "HTML"; a tall height is capped at 2000.
    let out = f
        .render(
            &me,
            json!({"html": "<p>x</p>", "title": "   ", "height": 99999}),
        )
        .await;
    assert_eq!(out["value"]["htmlRender"]["title"], "HTML", "{out}");
    assert_eq!(out["value"]["htmlRender"]["height"], 2000);
    // A fragment is wrapped in a full document with the Visualize root element (Part 12); the
    // egress lockdown opens its head.
    assert_eq!(
        f.page(&thread, &out),
        format!(
            r#"<!doctype html><html><head>{}{META}{BOOTSTRAP}</head><body><div id="goat-viz-root"><p>x</p></div></body></html>"#,
            egress_lockdown_bootstrap()
        )
    );
}

#[tokio::test]
async fn viewport_heights_and_a_wrong_source_count_are_refused() {
    let f = Fixture::new().await;
    let thread = f.thread("refusals", None).await;
    let me = f.caller(&thread).await;
    // Part 12 Visualize: a viewport height unit is no longer refused; the bootstrap clamps the
    // grow-again loop it caused, so the page is published.
    let out = f
        .render(
            &me,
            json!({"html": "<style>main{min-height:100dvh}</style><main></main>", "title": "t", "height": 400}),
        )
        .await;
    assert_eq!(out["status"], "ok", "{out}");
    let page = f.write("both.html", b"<!doctype html><p>x</p>");
    for args in [
        json!({"title": "t", "height": 400}),
        json!({"html": "<p>x</p>", "path": page, "title": "t", "height": 400}),
    ] {
        assert_eq!(
            refusal(&f.render(&me, args).await),
            (
                "invalid_request",
                "invalid_request",
                "Pass exactly one of html or path."
            )
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_path_is_read_only_when_it_is_a_plain_local_html_document() {
    let f = Fixture::new().await;
    let thread = f.thread("paths", None).await;
    let me = f.caller(&thread).await;
    let good = f.write(
        "page.HTML",
        b"\n  <!DOCTYPE html><html><body>from disk</body></html>",
    );
    let out = f
        .render(&me, json!({"path": good, "title": "Disk", "height": 300}))
        .await;
    assert_eq!(out["status"], "ok", "{out}");
    assert!(f.page(&thread, &out).contains("<body>from disk</body>"));

    let secret = f.write("secret.txt", b"<html>TOKEN=1</html>");
    let link = f.files.path().join("link.html");
    std::os::unix::fs::symlink(&secret, &link).unwrap();
    let hard = f.files.path().join("hard.html");
    std::fs::hard_link(f.write("twice.html", b"<html><p>x</p></html>"), &hard).unwrap();
    let not_a_page = f.write("env.html", b"SECRET=1\n<html>");
    let internal = f.dir.path().join("inside.html");
    std::fs::write(&internal, b"<!doctype html><p>x</p>").unwrap();
    for path in [
        "page.html".to_string(),
        secret.clone(),
        f.write("page.txt", b"<!doctype html>"),
        link.to_str().unwrap().into(),
        hard.to_str().unwrap().into(),
        not_a_page,
        internal.to_str().unwrap().into(),
        f.files.path().join("missing.html").to_str().unwrap().into(),
        "//server/share/page.html".into(),
    ] {
        let out = f
            .render(&me, json!({"path": path, "title": "t", "height": 300}))
            .await;
        assert_eq!(
            refusal(&out),
            (
                "invalid_request",
                "invalid_request",
                format!("{path} is not a readable HTML file. Pass an absolute path to a regular .html file containing HTML markup, or pass html instead.").as_str()
            ),
            "{path}"
        );
    }

    // Only a full-access thread may pass a path.
    let supervised = f
        .thread("supervised", Some(RuntimeMode::ApprovalRequired))
        .await;
    let them = f.caller(&supervised).await;
    assert_eq!(
        refusal(
            &f.render(&them, json!({"path": good, "title": "t", "height": 300}))
                .await
        ),
        (
            "permission_denied",
            "capability_denied",
            "Pass html instead of path: only full-access threads may pass a path."
        )
    );
    let inline = f
        .render(
            &them,
            json!({"html": "<p>x</p>", "title": "t", "height": 300}),
        )
        .await;
    assert_eq!(inline["status"], "ok", "{inline}");
}

#[tokio::test]
async fn local_images_are_inlined_and_missing_ones_refused() {
    let f = Fixture::new().await;
    let thread = f.thread("images", None).await;
    let me = f.caller(&thread).await;
    let png = f.write("shot.png", PNG);
    let html = format!(
        r#"<html><head></head><body><img src="{png}"><div style="background:url({png})"></div><!-- <img src="/nowhere.png"> --></body></html>"#
    );
    let out = f
        .render(&me, json!({"html": html, "title": "t", "height": 300}))
        .await;
    assert_eq!(out["status"], "ok", "{out}");
    let page = f.page(&thread, &out);
    let data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAA=";
    assert!(page.contains(&format!(r#"<img src="{data}">"#)), "{page}");
    assert!(page.contains(&format!("url({data})")), "{page}");
    assert!(!page.contains(&png), "no local path left");

    // A missing file and a file that is not an image (renamed secret) are refused by path.
    let renamed = f.write("key.png", b"-----BEGIN PRIVATE KEY-----");
    let missing = f.files.path().join("gone.png");
    let missing = missing.to_str().unwrap();
    let html = format!(r#"<img src="{missing}"><img src='{renamed}'>"#);
    let out = f
        .render(&me, json!({"html": html, "title": "t", "height": 300}))
        .await;
    assert_eq!(
        refusal(&out),
        (
            "invalid_request",
            "invalid_request",
            format!("These local images could not be read: {missing}, {renamed}. Use absolute paths to existing image files, or remove them.").as_str()
        )
    );
}

async fn goat_call(url: &str, token: &str, args: Value) -> Value {
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"html.render","args":args}}}))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success());
    let body: Value = res.json().await.unwrap();
    body["result"]["structuredContent"].clone()
}

#[tokio::test]
async fn a_retry_with_the_same_client_request_id_returns_the_first_page() {
    let f = Fixture::new().await;
    let thread = f.thread("keyed", None).await;
    let _ = f.caller(&thread).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let mcp: Arc<dyn McpHost> = Arc::new(goat2_host_mcp_dispatch::McpSurface(f.host.clone()));
    tokio::spawn(axum::serve(listener, goat2_host::mcp::router(mcp)).into_future());
    let token = f.token(&thread);

    let args =
        json!({"html": "<p>once</p>", "title": "Once", "height": 200, "clientRequestId": "page-1"});
    let first = goat_call(&url, &token, args.clone()).await;
    assert_eq!(first["status"], "ok", "{first}");
    let again = goat_call(&url, &token, args).await;
    assert_eq!(again, first, "the same page, not a second one");
    let other = goat_call(
        &url,
        &token,
        json!({"html": "<p>once</p>", "title": "Once", "height": 200, "clientRequestId": "page-2"}),
    )
    .await;
    assert_ne!(
        other["value"]["htmlRender"]["attachmentId"],
        first["value"]["htmlRender"]["attachmentId"]
    );

    // v1's Schema checks answer invalid_params before anything runs.
    for (args, why) in [
        (json!({"html": "", "title": "t", "height": 100}), "html"),
        (
            json!({"html": "<p>x</p>", "title": "", "height": 100}),
            "title",
        ),
        (
            json!({"html": "<p>x</p>", "title": "x".repeat(201), "height": 100}),
            "title",
        ),
        (json!({"html": "<p>x</p>", "height": 100}), "title"),
        (
            json!({"html": "<p>x</p>", "title": "t", "height": 100, "width": 3}),
            "width",
        ),
        (
            json!({"path": format!("/{}.html", "a".repeat(5000)), "title": "t", "height": 100}),
            "path",
        ),
    ] {
        let out = goat_call(&url, &token, args).await;
        assert_eq!(out["error"]["reason"], "invalid_params", "{why}: {out}");
        assert!(
            out["error"]["message"].as_str().unwrap().contains(why),
            "{out}"
        );
    }
}

const MIB: u64 = 1024 * 1024;

/// A sparse file of this size starting with head (stat sees the size, nothing large is written).
fn sparse(path: &std::path::Path, head: &[u8], size: u64) -> String {
    use std::io::Write;
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(head).unwrap();
    file.set_len(size).unwrap();
    path.to_str().unwrap().to_string()
}

fn mkfifo(path: &std::path::Path) -> String {
    assert!(
        std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
    path.to_str().unwrap().to_string()
}

#[tokio::test]
async fn size_limits_fifos_and_the_data_folder_are_refused_without_blocking() {
    let f = Fixture::new().await;
    let thread = f.thread("limits", None).await;
    let me = f.caller(&thread).await;
    let dir = f.files.path();
    let bounded = |v| tokio::time::timeout(Duration::from_secs(20), v);

    let big = sparse(&dir.join("big.html"), b"<!doctype html>", 26 * MIB);
    let out = f
        .render(&me, json!({"path": big, "title": "t", "height": 300}))
        .await;
    let expected = format!("{big} is 26.0 MiB; a page must be at most 25.0 MiB.");
    assert_eq!(refusal(&out).2, expected);

    let huge = sparse(&dir.join("huge.png"), PNG, 11 * MIB);
    let out = f
        .render(
            &me,
            json!({"html": format!(r#"<img src="{huge}">"#), "title": "t", "height": 300}),
        )
        .await;
    let expected = format!("{huge} is 11.0 MiB; each local image must be at most 10.0 MiB.");
    assert_eq!(refusal(&out).2, expected);

    // Three images under the per-image cap that cannot fit one page together.
    let html: String = (0..3)
        .map(|i| {
            let p = sparse(&dir.join(format!("part{i}.png")), PNG, 9 * MIB);
            format!(r#"<img src="{p}">"#)
        })
        .collect();
    let out = f
        .render(&me, json!({"html": html, "title": "t", "height": 300}))
        .await;
    let message = refusal(&out).2;
    let size_mib: f64 = message
        .strip_prefix("With its images inlined the page is ")
        .and_then(|s| s.strip_suffix(" MiB; the limit is 25.0 MiB. Use smaller images."))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("unexpected inlined-page size refusal: {message}"));
    assert!(
        (36.0..36.5).contains(&size_mib),
        "expected ~36 MiB inlined page size, got {size_mib} ({message})"
    );

    // A FIFO named .html is never opened, so the call cannot block on it.
    let fifo_page = mkfifo(&dir.join("pipe.html"));
    let out = bounded(f.render(&me, json!({"path": fifo_page, "title": "t", "height": 300})))
        .await
        .expect("a FIFO page must not block");
    assert!(
        refusal(&out)
            .2
            .starts_with(&format!("{fifo_page} is not a readable HTML file."))
    );

    // A FIFO image and an image inside the host's data folder are not read.
    let fifo_image = mkfifo(&dir.join("pipe.png"));
    let inside = f.dir.path().join("inside.png");
    std::fs::write(&inside, PNG).unwrap();
    let inside = inside.to_str().unwrap().to_string();
    let html = format!(r#"<img src="{fifo_image}"><img src="{inside}">"#);
    let out = bounded(f.render(&me, json!({"html": html, "title": "t", "height": 300})))
        .await
        .expect("a FIFO image must not block");
    assert_eq!(
        refusal(&out).2,
        format!(
            "These local images could not be read: {fifo_image}, {inside}. Use absolute paths to existing image files, or remove them."
        )
    );
}

#[tokio::test]
async fn a_page_with_many_references_to_one_image_is_inlined_quickly() {
    let f = Fixture::new().await;
    let thread = f.thread("many", None).await;
    let me = f.caller(&thread).await;
    let png = f.write("s.png", PNG);
    let html = format!(r#"<img src="{png}">"#).repeat(2_000);
    let started = Instant::now();
    let out = f
        .render(&me, json!({"html": html, "title": "t", "height": 300}))
        .await;
    let took = started.elapsed();
    assert_eq!(out["status"], "ok", "{out}");
    assert!(took < Duration::from_secs(10), "took {took:?}");
    let page = f.page(&thread, &out);
    assert_eq!(page.matches("data:image/png;base64,").count(), 2_000);
}

#[tokio::test]
async fn a_call_from_a_run_that_has_ended_keeps_nothing() {
    let f = Fixture::new().await;
    let thread = f.thread("ended", None).await;
    let me = f.caller(&thread).await;
    f.fake.finish_turn(&thread, "done");
    let start = Instant::now();
    let grant = f.host.mcp().grant(&f.token(&thread)).unwrap();
    while f.host.mcp().caller(&grant).await.is_ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "run never ended");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Refused before anything is read or prepared (lane E): a page that preparing would refuse
    // (a viewport height unit) still answers no_active_run.
    let out = f
        .render(
            &me,
            json!({"html": "<p style=\"height:100vh\">late</p>", "title": "t", "height": 300}),
        )
        .await;
    assert_eq!(refusal(&out).1, "no_active_run");
}

/// Antigravity replaces html.render's result with a summary, so its row reaches the host without
/// the page. The host gives the row the page it published in this run, matched by the title and
/// height the driver logs (v1 recordHtmlRender / takeHtmlRender); a row whose keys match nothing
/// stays as it came.
#[tokio::test]
async fn a_row_that_lost_its_result_gets_the_page_published_in_its_run() {
    let f = Fixture::new().await;
    let thread = f.thread("recover", None).await;
    let me = f.caller(&thread).await;
    let out = f
        .render(
            &me,
            json!({"html": "<p>chart</p>", "title": "Weekly chart", "height": 240}),
        )
        .await;
    let id = out["value"]["htmlRender"]["attachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("not published: {out}"))
        .to_string();
    // Antigravity's own GOAT tool row (goat.html_render), input as the ACP driver logs it (P2-B).
    let direct = f
        .render(
            &me,
            json!({"html": "<p>direct</p>", "title": "Direct chart", "height": 300}),
        )
        .await;
    let direct_id = direct["value"]["htmlRender"]["attachmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("not published: {direct}"))
        .to_string();
    let turn = f.fake.active_turn(&thread).expect("a running turn");
    let row = |item: &str, tool: &str, input: Value| {
        let item = goat2_contracts::TurnItem {
            id: item.into(),
            thread_id: thread.clone(),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 3,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-01-01T00:00:00Z".into(),
            body: goat2_contracts::TurnItemBody::DynamicTool {
                tool_name: Some(tool.into()),
                input,
                output: Some(json!("Summary of published")),
                output_omitted: None,
                tool_summary: None,
                output_meta: None,
            },
        };
        goat2_host::engine::EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(item),
            locator: None,
        }
    };
    let page_input =
        |title: &str, height: u32| json!({"path": "html.render", "title": title, "height": height});
    assert!(f.fake.emit(
        &thread,
        row("tool-other", "goat_call", page_input("Other title", 240))
    ));
    assert!(f.fake.emit(
        &thread,
        row("tool-page", "goat_call", page_input("Weekly chart", 240))
    ));
    // Antigravity's own GOAT tool answered with a summary: the row the ACP driver builds for it
    // (goat2-engine-acp items::tool_body, P2-B) is goat.html_render with {path, title, height}.
    let driver_row = |raw_input: Value| {
        let mut state = goat2_engine_acp::items::ToolState {
            tool_call_id: "agy".into(),
            ..Default::default()
        };
        state.merge(
            &json!({"title": "Running html_render", "kind": "other", "status": "completed",
            "rawInput": raw_input, "rawOutput": "Summary of published"}),
        );
        match goat2_engine_acp::items::tool_body(&state) {
            goat2_contracts::TurnItemBody::DynamicTool {
                tool_name,
                input,
                output_meta,
                ..
            } => {
                assert!(output_meta.is_none(), "a summary has no metadata");
                (tool_name.expect("an MCP row"), input)
            }
            other => panic!("not an MCP row: {other:?}"),
        }
    };
    // No height sent: no page, and the record stays for the next row.
    let (tool, input) =
        driver_row(json!({"html": "<p>direct</p>", "title": "Direct chart", "height": "300"}));
    assert_eq!(
        input,
        json!({"path": "html.render", "title": "Direct chart"})
    );
    assert!(
        f.fake
            .emit(&thread, row("tool-direct-no-height", &tool, input))
    );
    let (tool, input) =
        driver_row(json!({"html": "<p>direct</p>", "title": "  Direct chart\n", "height": 300}));
    assert_eq!(tool, "goat.html_render");
    assert!(f.fake.emit(&thread, row("tool-direct", &tool, input)));
    let start = Instant::now();
    let meta = |item: &str| {
        f.host
            .store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .find_map(|line| match line.event {
                goat2_contracts::LogEvent::ItemCompleted(done) if done.item.id.as_str() == item => {
                    Some(serde_json::to_value(&done.item.body).unwrap())
                }
                _ => None,
            })
    };
    while meta("tool-direct").is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "row never logged"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let page = meta("tool-page").unwrap();
    assert_eq!(
        page["outputMeta"]["htmlRender"]["attachmentId"], id,
        "{page}"
    );
    assert_eq!(page["outputMeta"]["htmlRender"]["title"], "Weekly chart");
    let other = meta("tool-other").expect("logged first");
    assert!(other.get("outputMeta").is_none(), "{other}");
    let no_height = meta("tool-direct-no-height").expect("logged before tool-direct");
    assert!(no_height.get("outputMeta").is_none(), "{no_height}");
    let direct = meta("tool-direct").unwrap();
    assert_eq!(
        direct["outputMeta"]["htmlRender"]["attachmentId"], direct_id,
        "{direct}"
    );
    assert_eq!(direct["outputMeta"]["htmlRender"]["title"], "Direct chart");
    assert_eq!(direct["outputMeta"]["htmlRender"]["height"], 300);
}
