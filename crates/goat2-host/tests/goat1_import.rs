//! #5518: `import_goat1_threads` end to end through a live host's WebSocket API, against a
//! synthetic GOAT 1 database in a scratch folder (never a real GOAT 1 or GOAT 2 data folder).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{LogEvent, ThreadId};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_testkit as _;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "goat1-import-test-token";

/// The GOAT 1 tables the importer reads (`055_OrchestrationV2.ts`, `005_Projections.ts` @ 916b5ccc1b2).
fn goat1_folder(root: &Path, project_root: &Path) -> std::path::PathBuf {
    let userdata = root.join("goat1").join("userdata");
    std::fs::create_dir_all(&userdata).unwrap();
    let db = Connection::open(userdata.join("statev2.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT NOT NULL,
           workspace_root TEXT NOT NULL, default_model TEXT, scripts_json TEXT NOT NULL,
           created_at TEXT NOT NULL, updated_at TEXT NOT NULL, deleted_at TEXT);
         CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY,
           project_id TEXT NOT NULL, title TEXT NOT NULL, default_provider TEXT NOT NULL,
           runtime_mode TEXT NOT NULL, interaction_mode TEXT NOT NULL,
           active_provider_thread_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
           archived_at TEXT, deleted_at TEXT, payload_json TEXT NOT NULL);
         CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY,
           thread_id TEXT NOT NULL, ordinal INTEGER NOT NULL, provider TEXT NOT NULL,
           provider_thread_id TEXT, status TEXT NOT NULL, requested_at TEXT NOT NULL,
           completed_at TEXT, payload_json TEXT NOT NULL);
         CREATE TABLE orchestration_v2_projection_turn_items (turn_item_id TEXT PRIMARY KEY,
           thread_id TEXT NOT NULL, run_id TEXT, node_id TEXT, provider_thread_id TEXT,
           provider_turn_id TEXT, parent_item_id TEXT, ordinal INTEGER NOT NULL, type TEXT NOT NULL,
           status TEXT NOT NULL, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL);",
    )
    .unwrap();
    let at = "2025-01-02T03:00:00.000Z";
    db.execute(
        "INSERT INTO projection_projects VALUES ('p1', 'Repo', ?1, NULL, '[]', ?2, ?2, NULL)",
        params![project_root.to_string_lossy(), at],
    )
    .unwrap();
    let thread = json!({"id": "thread-g1", "title": "From GOAT 1", "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "gpt-5-codex"}, "runtimeMode": "full-access",
        "worktreePath": null, "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread-g1"}});
    db.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('thread-g1', 'p1', 'From GOAT 1',
           'codex', 'full-access', 'default', NULL, ?1, ?1, NULL, NULL, ?2)",
        params![at, thread.to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO orchestration_v2_projection_runs VALUES ('run-g1', 'thread-g1', 1, 'codex', NULL,
           'completed', ?1, ?1, ?2)",
        params![at, json!({"userMessageId": "msg-g1"}).to_string()],
    )
    .unwrap();
    let base = |id: &str, ordinal: i64, body: Value| {
        let mut item = json!({"id": id, "threadId": "thread-g1", "runId": "run-g1", "ordinal": ordinal,
            "status": "completed", "title": null, "startedAt": at, "completedAt": at, "updatedAt": at,
            "parentItemId": null, "nativeItemRef": null, "providerThreadId": null, "providerTurnId": null});
        item.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        item
    };
    for (id, ordinal, kind, body) in [
        (
            "item-u",
            1,
            "user_message",
            json!({"type": "user_message", "createdBy": "user", "creationSource": "web",
            "messageId": "msg-g1", "inputIntent": "turn_start", "text": "hello from GOAT 1", "attachments": []}),
        ),
        (
            "item-a",
            2,
            "assistant_message",
            json!({"type": "assistant_message", "messageId": "msg-a",
            "text": "hi from GOAT 1", "streaming": false}),
        ),
    ] {
        db.execute(
            "INSERT INTO orchestration_v2_projection_turn_items VALUES (?1, 'thread-g1', 'run-g1',
               NULL, NULL, NULL, NULL, ?2, ?3, 'completed', ?4, ?5)",
            params![id, ordinal, kind, at, base(id, ordinal, body).to_string()],
        )
        .unwrap();
    }
    userdata
}

struct Running {
    host: Host,
    url: String,
    server: tokio::task::JoinHandle<()>,
}

async fn start(data_dir: &Path) -> Running {
    let opts = HostOptions::new(data_dir.to_path_buf(), 1, TOKEN.into(), "/tmp".into());
    let (store, _) = LaneAStore::open(data_dir).unwrap();
    let stall = StallRecorder::open(data_dir).unwrap();
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .expect("open host");
    let app = goat2_host::ws::router(Arc::new(host.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Running {
        host,
        url: format!("ws://{addr}/ws?token={TOKEN}"),
        server,
    }
}

impl Running {
    async fn stop(self) {
        self.server.abort();
        let _ = self.server.await;
        self.host.shutdown().await;
    }

    /// Send one frame and wait for its command result.
    async fn command(&self, frame: Value) -> Value {
        let (mut ws, _) = tokio_tungstenite::connect_async(&self.url).await.unwrap();
        let req_id = frame["reqId"].as_str().unwrap().to_owned();
        ws.send(Message::Text(frame.to_string().into()))
            .await
            .unwrap();
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(60), ws.next())
                .await
                .expect("reply in time")
                .expect("socket open")
                .expect("frame");
            let Message::Text(text) = msg else { continue };
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == "command_result" && value["reqId"] == req_id.as_str() {
                return value;
            }
        }
    }
}

#[tokio::test]
async fn a_live_host_imports_goat1_threads_once_and_keeps_them_across_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("goat2-data");
    let project_root = root.path().join("repo");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&project_root).unwrap();
    let userdata = goat1_folder(root.path(), &project_root);
    let from = userdata.to_string_lossy().into_owned();
    let running = start(&data).await;

    let dry = running
        .command(json!({"type": "import_goat1_threads", "reqId": "r-dry", "clientRequestId": "c-dry", "from": from, "dryRun": true}))
        .await;
    assert_eq!(dry["ok"], true, "{dry}");
    assert_eq!(dry["value"]["goat1Import"]["dryRun"], true);
    assert_eq!(dry["value"]["goat1Import"]["threadsImported"], 1);
    let id = ThreadId::new("thread-g1");
    assert!(
        running.host.store().card(&id).is_none(),
        "a dry run writes nothing"
    );

    let done = running
        .command(json!({"type": "import_goat1_threads", "reqId": "r-1", "clientRequestId": "c-1", "from": from}))
        .await;
    assert_eq!(done["ok"], true, "{done}");
    let report = &done["value"]["goat1Import"];
    assert_eq!(report["threadsImported"], 1, "{report}");
    assert_eq!(report["projectsCreated"], 1, "{report}");
    let card = running.host.store().card(&id).expect("imported");
    assert_eq!(card.title, "From GOAT 1");
    assert!(
        card.project_id.is_some(),
        "the GOAT 1 project became a GOAT 2 project"
    );
    let lines = running.host.store().read_after(&id, 0).unwrap();
    assert!(
        lines.iter().any(
            |l| matches!(&l.event, LogEvent::InputAccepted(a) if a.text == "hello from GOAT 1")
        )
    );
    assert!(
        lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::RunAccepted(a) if a.engine_turn_ref.is_none()))
    );

    let again = running
        .command(json!({"type": "import_goat1_threads", "reqId": "r-2", "clientRequestId": "c-2", "from": from}))
        .await;
    assert_eq!(
        again["value"]["goat1Import"]["threadsImported"], 0,
        "{again}"
    );
    assert_eq!(
        again["value"]["goat1Import"]["threadsAlreadyPresent"], 1,
        "{again}"
    );
    assert_eq!(
        again["value"]["goat1Import"]["projectsCreated"], 0,
        "{again}"
    );

    let relative = running
        .command(json!({"type": "import_goat1_threads", "reqId": "r-3", "clientRequestId": "c-3", "from": "goat1/userdata"}))
        .await;
    assert_eq!(relative["ok"], false, "{relative}");
    running.stop().await;

    // The imported thread is an ordinary thread of this data folder now.
    let running = start(&data).await;
    let card = running
        .host
        .store()
        .card(&id)
        .expect("still there after a restart");
    assert_eq!(card.title, "From GOAT 1");
    running.stop().await;
}

#[test]
fn the_goat1_import_is_desktop_only_and_not_an_agent_tool() {
    assert!(!goat2_host::ws::phone::phone_frame_allowed(
        &goat2_contracts::ClientFrame::ImportGoat1Threads {
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            from: None,
            dry_run: false,
        }
    ));
    let catalog_dir = Path::new(goat2_host_mcp_catalog::CATALOG_DIR).join("catalog");
    for entry in std::fs::read_dir(&catalog_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains("import_goat1_threads"), "{}", path.display());
        }
    }
}
