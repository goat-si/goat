//! External jobs on the live host (capability `external_jobs/1`): an outside client's launches over HTTP `/mcp`
//! make jobs, and the app reads, follows and acts on them over the WebSocket.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, ProjectText};
use goat2_host::api::WsHost as _;
use goat2_host::auth::{ClientTokenMode, CreateClientTokenRequest};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::server::Running;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn cfg(dir: &Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-token".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: Some("install-external-jobs".into()),
    }
}

async fn project(running: &Running, root: &Path) -> String {
    std::fs::create_dir_all(root).unwrap();
    let id = running
        .host
        .command(ClientFrame::CreateProject {
            req_id: "p".into(),
            client_request_id: "p".into(),
            title: ProjectText::parse("P").unwrap(),
            workspace_root: Some(ProjectText::parse(&root.display().to_string()).unwrap()),
            create_workspace_root_if_missing: Some(false),
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap()
        .project_created
        .unwrap()
        .project
        .id;
    id.as_str().to_owned()
}

struct Client {
    http: reqwest::Client,
    url: String,
    token: String,
}

impl Client {
    fn new(running: &Running, label: &str) -> Self {
        let made = running
            .host
            .secrets_state()
            .client_tokens()
            .create(CreateClientTokenRequest {
                label: label.to_owned(),
                mode: Some(ClientTokenMode::FullAccess),
                scopes: None,
                ttl_secs: Some(3600),
            })
            .unwrap();
        Self {
            http: reqwest::Client::new(),
            url: running.ready.mcp_url.clone(),
            token: made.token,
        }
    }

    async fn rpc(&self, method: &str, params: Value, headers: &[(&str, &str)]) -> Value {
        let mut request = self
            .http
            .post(&self.url)
            .header("accept", "application/json, text/event-stream")
            .bearer_auth(&self.token)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request.send().await.unwrap().json().await.unwrap()
    }

    async fn call(&self, path: &str, args: Value, headers: &[(&str, &str)]) -> Value {
        let params = json!({"name": "goat_call", "arguments": {"path": path, "args": args}});
        let answer = self.rpc("tools/call", params, headers).await;
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text)).unwrap()
    }

    async fn launch(&self, mut args: Value, headers: &[(&str, &str)]) -> Value {
        args["modelSelection"] = json!({"instanceId": "codex", "model": "test-model"});
        let answer = self.call("thread.launch", args, headers).await;
        assert_eq!(answer["status"], "ok", "{answer}");
        answer["value"].clone()
    }
}

async fn send(ws: &mut Socket, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

/// The next frame that `want` accepts, within 10 s.
async fn next_where(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let message = ws.next().await.expect("open").expect("a message");
            let Message::Text(text) = message else {
                continue;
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

async fn ask(ws: &mut Socket, frame: Value) -> Value {
    let id = frame["reqId"].clone();
    send(ws, frame).await;
    next_where(ws, |f| f["type"] == "command_result" && f["reqId"] == id).await
}

#[tokio::test]
async fn an_outside_clients_jobs_are_read_followed_and_acted_on_over_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running =
        goat2_host::server::start_with_engine(cfg(dir.path()), Some(Arc::new(fake.clone())))
            .await
            .unwrap();
    let project = project(&running, &dir.path().join("w")).await;
    let url = format!("ws://127.0.0.1:{}/ws?token=ui-token", running.ready.port);
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    send(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = next_where(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(status["externalJobs"], true);
    send(
        &mut ws,
        json!({"type": "subscribe_external_jobs", "subId": "j"}),
    )
    .await;
    let first = next_where(&mut ws, |f| f["type"] == "external_jobs").await;
    assert_eq!(first["active"], json!([]));
    assert_eq!(
        (
            &first["activeTotal"],
            &first["pastTotal"],
            &first["archivedTotal"]
        ),
        (&json!(0), &json!(0), &json!(0))
    );

    // A keyed launch runs in a task of its own: the client's name, session and transport go with it.
    let client = Client::new(&running, "Laptop");
    let hello = json!({"protocolVersion": "2025-03-26", "capabilities": {},
        "clientInfo": {"name": "claude-code", "version": "1"}});
    client.rpc("initialize", hello, &[]).await;
    let session = [("x-goat-session", "s-1"), ("x-goat-transport", "cli")];
    let quiet = client
        .launch(
            json!({"title": "Fix login", "projectId": project, "clientRequestId": "k1"}),
            &session,
        )
        .await;
    assert_eq!(quiet["job"]["grouping"], "session", "{quiet}");
    let job = quiet["job"]["jobId"].clone();
    let made = next_where(&mut ws, |f| {
        f["type"] == "external_jobs" && f["pastTotal"] == 1
    })
    .await;
    assert_eq!(made["active"], json!([]));
    assert_eq!(made["changedJobIds"], json!([job]));

    let busy = client
        .launch(
            json!({"title": "Add test", "projectId": project, "message": "go", "clientRequestId": "k2"}),
            &session,
        )
        .await;
    assert_eq!(busy["job"]["jobId"], job, "one session, one job");
    let working = next_where(&mut ws, |f| {
        f["type"] == "external_jobs" && f["active"][0]["runningThreads"] == 1
    })
    .await;
    let shown = &working["active"][0];
    assert_eq!(shown["jobId"], job);
    assert_eq!(shown["totalThreads"], 2);
    assert_eq!(shown["originClient"]["label"], "Laptop");
    assert_eq!(shown["originClient"]["agentHint"], "claude-code");
    assert_eq!(shown["originClient"]["kind"], "claude_code");
    assert_eq!(shown["originClient"]["transport"], "cli");
    assert!(
        !working.to_string().contains("Add test"),
        "no thread card in the feed"
    );
    assert_eq!(
        (&working["activeTotal"], &working["pastTotal"]),
        (&json!(1), &json!(0))
    );

    let detail = ask(
        &mut ws,
        json!({"type": "external_job_detail", "reqId": "d", "jobId": job}),
    )
    .await;
    let detail = &detail["value"]["externalJobDetail"];
    assert_eq!(detail["activeThreads"][0]["id"], busy["threadId"]);
    assert_eq!(detail["activeThreads"][0]["externalJobId"], job);
    assert_eq!(detail["completedThreads"][0]["id"], quiet["threadId"]);

    // Archived with a thread at work: still active.
    let archive = |id: &str, on: bool| json!({"type": "external_job_archive", "reqId": id, "clientRequestId": id, "jobId": job, "archived": on});
    let archived = ask(&mut ws, archive("a1", true)).await;
    assert_eq!(
        archived["value"]["externalJobAction"]["affected"], 1,
        "{archived}"
    );
    let frame = next_where(&mut ws, |f| {
        f["type"] == "external_jobs" && f["active"][0]["archivedAt"].is_string()
    })
    .await;
    assert_eq!(
        (&frame["activeTotal"], &frame["archivedTotal"]),
        (&json!(1), &json!(0))
    );

    let stopped = ask(
        &mut ws,
        json!({"type": "external_job_stop_running", "reqId": "s", "clientRequestId": "s", "jobId": job}),
    )
    .await;
    assert_eq!(
        stopped["value"]["externalJobAction"]["affected"], 1,
        "{stopped}"
    );
    assert!(
        stopped["value"]["externalJobAction"]
            .get("failed")
            .is_none(),
        "{stopped}"
    );
    next_where(&mut ws, |f| {
        f["type"] == "external_jobs" && f["archivedTotal"] == 1
    })
    .await;

    let read = ask(
        &mut ws,
        json!({"type": "external_job_mark_read", "reqId": "m", "clientRequestId": "m", "jobId": job}),
    )
    .await;
    assert_eq!(read["ok"], true, "{read}");
    let list = ask(
        &mut ws,
        json!({"type": "external_job_list", "reqId": "l", "state": "archived"}),
    )
    .await;
    let list = &list["value"]["externalJobList"];
    assert_eq!(list["total"], 1);
    assert_eq!(list["jobs"][0]["unreadThreads"], 0, "{list}");

    // A new launch into the archived job brings it back.
    client
        .launch(
            json!({"title": "Again", "projectId": project, "clientRequestId": "k3"}),
            &session,
        )
        .await;
    next_where(&mut ws, |f| {
        f["type"] == "external_jobs" && f["archivedTotal"] == 0 && f["pastTotal"] == 1
    })
    .await;

    let missing = ask(
        &mut ws,
        json!({"type": "external_job_detail", "reqId": "x", "jobId": "job_none"}),
    )
    .await;
    assert_eq!(missing["error"]["reason"], "job_not_found", "{missing}");
    running.shutdown().await;
}

#[tokio::test]
async fn a_read_only_client_makes_no_job_whatever_it_calls_itself() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let mut client = Client::new(&running, "Owner");
    client.token = running
        .host
        .secrets_state()
        .client_tokens()
        .create(CreateClientTokenRequest {
            label: "Reader".into(),
            mode: Some(ClientTokenMode::ReadOnly),
            scopes: None,
            ttl_secs: Some(3600),
        })
        .unwrap()
        .token;
    let claims = [
        ("x-goat-agent", "Owner full-access"),
        ("x-goat-session", "s"),
    ];
    let refused = client
        .call(
            "job.create",
            json!({"title": "T", "agent": "Owner", "clientRequestId": "c1"}),
            &claims,
        )
        .await;
    assert_eq!(refused["status"], "error", "{refused}");
    assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
    let listed = client.call("job.list", json!({}), &claims).await;
    assert_eq!(listed["value"]["total"], 0, "{listed}");
    running.shutdown().await;
}
