//! Links to artifacts and `window.goat.ai` on the live host (AGENTS.md: every capability flag has a
//! host-handler test): `host_status.artifactShares` with `artifact_share` over the UI socket and a
//! guest at the link's own address, and `host_status.artifactAi` with the AI route behind the handle
//! `artifact_render_open` gives.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ArtifactCapabilities, ArtifactKind};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host_store::artifacts::CreateArtifact;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const UI_TOKEN: &str = "ui-share-token";

struct Live {
    dir: tempfile::TempDir,
    running: goat2_host::server::Running,
    ws: Socket,
    sent: u32,
}

impl Live {
    async fn start() -> Self {
        // SAFETY: every test of this binary sets the same value before its host reads it.
        unsafe { std::env::set_var(goat2_host::artifacts::SWITCH_ENV, "1") };
        let dir = tempfile::tempdir().unwrap();
        let cfg = HostConfig {
            data_dir: dir.path().to_path_buf(),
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
            owner_id: Some("install-artifacts-share".into()),
        };
        let running = goat2_host::server::start(cfg).await.unwrap();
        let url = format!("{}?token={UI_TOKEN}", running.ready.ws_url);
        let ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
        Self {
            dir,
            running,
            ws,
            sent: 0,
        }
    }

    fn create(&self, kind: ArtifactKind, ai: bool, text: &str) -> String {
        let store = self.running.host.artifact_store().unwrap();
        let made = store.create(CreateArtifact {
            request: None,
            title: "Report".into(),
            kind,
            project_id: None,
            project_from_thread: false,
            thread_id: None,
            origin: Default::default(),
            capabilities: ArtifactCapabilities {
                ai,
                ..Default::default()
            },
            labels: Default::default(),
            text: text.into(),
        });
        made.unwrap().artifact.artifact_id.0
    }

    async fn frame(&mut self, want: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let Some(Ok(Message::Text(text))) = self.ws.next().await else {
                    panic!("the connection closed");
                };
                let frame: Value = serde_json::from_str(&text).unwrap();
                if want(&frame) {
                    break frame;
                }
            }
        })
        .await
        .expect("the frame arrives")
    }

    async fn send(&mut self, frame: Value) {
        self.ws
            .send(Message::text(frame.to_string()))
            .await
            .unwrap();
    }

    async fn command(&mut self, mut frame: Value) -> Value {
        self.sent += 1;
        let id = format!("r{}", self.sent);
        frame["reqId"] = json!(id);
        frame["clientRequestId"] = json!(format!("c-{id}"));
        self.send(frame).await;
        self.frame(|f| f["type"] == "command_result" && f["reqId"] == id.as_str())
            .await
    }

    async fn share(&mut self, artifact: &str, action: Value) -> Value {
        self.command(json!({"type": "artifact_share", "artifactId": artifact, "action": action}))
            .await
    }

    async fn link(&mut self, artifact: &str) -> Value {
        let reviewed = self
            .share(artifact, json!({"op": "review", "version": 1}))
            .await;
        let review = &reviewed["value"]["artifactShares"]["review"];
        let action = json!({"op": "create", "version": 1, "reviewSha256": review["reviewSha256"], "ttlMs": 3_600_000});
        let made = self.share(artifact, action).await;
        assert_eq!(made["ok"], true, "{made}");
        made["value"]["artifactShares"]["shares"][0].clone()
    }

    async fn status(&mut self) -> Value {
        self.send(json!({"type": "subscribe_host_status", "subId": "hs"}))
            .await;
        self.frame(|f| f["type"] == "host_status").await
    }
}

/// What a guest's browser asks with the secret part of `url`.
async fn open(url: &str) -> reqwest::Response {
    let (page, secret) = url.split_once('#').unwrap();
    let base = page.strip_suffix("/share/artifact").unwrap();
    reqwest::Client::new()
        .get(format!("{base}/api/artifacts/shared/open"))
        .bearer_auth(secret)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_guest_reads_the_reviewed_copy_until_the_link_ends_or_the_artifact_goes() {
    let mut live = Live::start().await;
    assert_eq!(live.status().await["artifactShares"], true);
    let text = "# Report\nSee /Users/someone/private/notes.md";
    let id = live.create(ArtifactKind::Markdown, false, text);

    let reviewed = live.share(&id, json!({"op": "review", "version": 1})).await;
    let review = &reviewed["value"]["artifactShares"]["review"];
    assert_eq!(
        review["findings"],
        json!([{"line": 2, "kind": "local_path"}])
    );
    // Nothing is shared by looking, and a review of something else approves nothing.
    assert_eq!(reviewed["value"]["artifactShares"]["shares"], json!([]));
    let wrong =
        json!({"op": "create", "version": 1, "reviewSha256": "0".repeat(64), "ttlMs": 60_000});
    let refused = live.share(&id, wrong).await;
    assert_eq!(refused["error"]["reason"], "redaction_review_required");

    let link = live.link(&id).await;
    let url = link["url"].as_str().unwrap().to_owned();
    assert!(url.contains("#g2s2."), "the secret is in the fragment");

    // The page answers a click on another site, unlike the host's own routes.
    let (page, _) = url.split_once('#').unwrap();
    let base = page.strip_suffix("/share/artifact").unwrap().to_owned();
    let clicked = reqwest::Client::new()
        .get(page)
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .send()
        .await
        .unwrap();
    assert_eq!(clicked.status(), 200);
    assert_eq!(clicked.headers()["cache-control"], "no-store");

    let copy = open(&url).await;
    assert_eq!(copy.status(), 200);
    let body = copy.text().await.unwrap();
    let data = live.dir.path().to_string_lossy().into_owned();
    let snapshot = link["snapshotId"].as_str().unwrap();
    for hidden in ["someone", &id, snapshot, data.as_str(), "sha256"] {
        assert!(!body.contains(hidden), "a guest reads {hidden}: {body}");
    }
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["title"],
        "Report"
    );

    // No route of the host is at the guests' address, and no guest route at the host's.
    for route in ["/", "/health", "/ws", "/api/artifacts/render/x/index.html"] {
        assert_eq!(
            reqwest::get(format!("{base}{route}"))
                .await
                .unwrap()
                .status(),
            404,
            "{route}"
        );
    }
    let host = format!(
        "http://127.0.0.1:{}/api/artifacts/shared/open",
        live.running.ready.port
    );
    assert_ne!(reqwest::get(host).await.unwrap().status(), 200);

    let ended = live
        .share(&id, json!({"op": "revoke", "snapshotId": snapshot}))
        .await;
    assert_eq!(ended["value"]["artifactShares"]["shares"], json!([]));
    assert_eq!(open(&url).await.status(), 404);

    // Deleting the artifact ends its links, too, and the address of the next link is the same.
    let again = live.link(&id).await["url"].as_str().unwrap().to_owned();
    assert!(again.starts_with(&base));
    assert_eq!(open(&again).await.status(), 200);
    let deleted = live
        .command(json!({"type": "artifact_delete", "artifactId": id, "expectedVersion": 1}))
        .await;
    assert_eq!(deleted["ok"], true, "{deleted}");
    // The copy went with the delete itself, before any guest asked.
    let copies = live.dir.path().join("artifact-shares/snapshots");
    assert_eq!(std::fs::read_dir(copies).unwrap().count(), 0);
    assert_eq!(open(&again).await.status(), 404);
}

#[tokio::test]
async fn an_artifact_asks_a_model_only_after_a_person_allows_it() {
    let mut live = Live::start().await;
    assert_eq!(live.status().await["artifactAi"], true);
    let render_open = |id: &str| json!({"type": "artifact_render_open", "artifactId": id, "shell": {"kind": "desktop", "origin": "goat2://app"}, "capabilities": {"storage": false, "ai": true}});

    let port = live.running.ready.port;
    let ask =
        |render: &Value, op: &'static str, handle: Option<String>, prompt: Option<&'static str>| {
            let mut body = json!({"frameGeneration": render["frameGeneration"]});
            if let Some(prompt) = prompt {
                body["prompt"] = json!(prompt);
            }
            let mut request = reqwest::Client::new()
                .post(format!("http://127.0.0.1:{port}/api/artifacts/ai/{op}"))
                .header("origin", "goat2://app")
                .header("content-type", "application/json")
                .body(body.to_string());
            if let Some(handle) = handle {
                request = request.bearer_auth(handle);
            }
            async move {
                let answer = request.send().await.unwrap();
                let status = answer.status().as_u16();
                let text = answer.text().await.unwrap();
                (
                    status,
                    serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
                )
            }
        };

    // Asking for the bridge is not enough: the artifact has to declare it.
    let plain = live.create(ArtifactKind::Html, false, "<p>plain</p>");
    let opened = live.command(render_open(&plain)).await;
    let undeclared = opened["value"]["artifactRender"].clone();
    assert!(undeclared["capabilities"].get("ai").is_none(), "{opened}");
    let its = undeclared["bridgeHandle"].as_str().map(str::to_owned);
    let (code, answer) = ask(&undeclared, "allow", its, None).await;
    assert_eq!(
        (code, &answer["code"]),
        (403, &json!("capability_not_granted"))
    );

    let id = live.create(ArtifactKind::Html, true, "<p>asks</p>");
    let opened = live.command(render_open(&id)).await;
    let render = opened["value"]["artifactRender"].clone();
    assert_eq!(render["capabilities"]["ai"], true, "{opened}");
    let handle = render["bridgeHandle"].as_str().map(str::to_owned);
    assert_ne!(
        ask(&render, "status", None, None).await.0,
        200,
        "no handle, no answer"
    );
    let (_, status) = ask(&render, "status", handle.clone(), None).await;
    assert_eq!(status["value"]["allowed"], false, "{status}");
    let (_, refused) = ask(&render, "complete", handle.clone(), Some("hi")).await;
    assert_eq!(refused["code"], "ai_consent_required", "{refused}");
    let (_, paused) = ask(&render, "pause", handle.clone(), None).await;
    assert_eq!(paused["value"]["paused"], true, "{paused}");
    ask(&render, "resume", handle.clone(), None).await;
    let (_, allowed) = ask(&render, "allow", handle.clone(), None).await;
    assert_eq!(allowed["value"]["allowed"], true, "{allowed}");
    // The fake engine has no proven tool-free launch, so even an allowed call runs nothing.
    let (code, answer) = ask(&render, "complete", handle.clone(), Some("hi")).await;
    assert_ne!(code, 200, "{answer}");
    assert_ne!(answer["code"], "ai_consent_required", "{answer}");
    let (_, stopped) = ask(&render, "stop", handle.clone(), None).await;
    assert_eq!(stopped["value"]["allowed"], false, "{stopped}");

    let reviewed = live.share(&id, json!({"op": "review", "version": 1})).await;
    assert_eq!(
        reviewed["value"]["artifactShares"]["review"]["blocked"],
        "capability_not_publishable"
    );

    // Consent goes with the artifact. Nothing is kept of one that has none and asked nothing today.
    ask(&render, "allow", handle, None).await;
    let ledger = live.dir.path().join("artifact-ai/ai.json");
    assert!(std::fs::read_to_string(&ledger).unwrap().contains(&id));
    let deleted = live
        .command(json!({"type": "artifact_delete", "artifactId": id, "expectedVersion": 1}))
        .await;
    assert_eq!(deleted["ok"], true, "{deleted}");
    assert!(!std::fs::read_to_string(&ledger).unwrap().contains(&id));
}
