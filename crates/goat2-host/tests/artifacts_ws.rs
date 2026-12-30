//! GOAT Artifacts P1-B socket capability on the live host (AGENTS.md: every capability flag has a
//! host-handler test). `host_status.artifacts` (capability `artifacts/1`) follows the store switch;
//! a client that subscribes gets one `artifact_updated` per committed change (never for a replay);
//! an older client that never subscribes gets no new frame type; with the switch off
//! `subscribe_artifacts` answers `not_available`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{RunId, RuntimeMode, ThreadId, ThreadKind};
use goat2_host::api::{Caller, McpHost, SurfaceResult};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::{
    make_host_with_artifacts, start_thread_with_options,
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open(artifacts: bool) -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    opts.artifacts_store_enabled = Some(artifacts);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.start(&[]).await.unwrap();
    (dir, host)
}

async fn serve(host: &Host) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, server)
}

async fn connect(url: &str) -> Socket {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn send(ws: &mut Socket, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

/// The next frame that `want` accepts, within 10 s.
async fn next_where(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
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

/// Every frame that arrives within `window`.
async fn drain(ws: &mut Socket, window: Duration) -> Vec<Value> {
    let mut frames = Vec::new();
    let _ = tokio::time::timeout(window, async {
        while let Some(Ok(message)) = ws.next().await {
            if let Message::Text(text) = message {
                frames.push(serde_json::from_str(&text).unwrap());
            }
        }
    })
    .await;
    frames
}

fn caller() -> Caller {
    Caller {
        process_generation: 1,
        thread_id: ThreadId::new("thr_ws"),
        run_id: RunId::new("run-1"),
        kind: ThreadKind::User,
    }
}

fn created_id(made: &Value) -> &str {
    made["value"]["artifactWrite"]["artifact"]["artifactId"]
        .as_str()
        .unwrap()
}

async fn call(host: &Host, path: &str, args: Value) -> Value {
    call_as(host, &caller(), path, args).await
}

async fn call_as(host: &Host, caller: &Caller, path: &str, args: Value) -> Value {
    match host.mcp().dispatch_extra(caller, path, args).await.unwrap() {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{path}: {other:?}"),
    }
}

async fn workspace_thread(host: &Host, fake: &FakeEngine) -> (tempfile::TempDir, ThreadId) {
    let workspace = tempfile::tempdir().unwrap();
    let (thread, _) = start_thread_with_options(
        host,
        fake,
        "artifact",
        &workspace.path().display().to_string(),
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    (workspace, thread)
}

async fn ui_socket(host: &Host) -> (tokio::task::JoinHandle<()>, Socket) {
    let (url, server) = serve(host).await;
    (server, connect(&url).await)
}

async fn with_feed(
    host: &Host,
    subscription: Value,
) -> (tokio::task::JoinHandle<()>, Socket, Socket) {
    let (url, server) = serve(host).await;
    let ws = connect(&url).await;
    let mut feed = connect(&url).await;
    send(&mut feed, subscription).await;
    host_status(&mut feed).await;
    (server, ws, feed)
}

async fn shutdown(server: &tokio::task::JoinHandle<()>, host: &Host) {
    server.abort();
    host.shutdown().await;
}

#[track_caller]
fn assert_reason(reply: &Value, expected: &str) {
    assert_eq!(reply["error"]["reason"], expected, "{reply}");
}

async fn next_update(feed: &mut Socket) -> Value {
    next_where(feed, |f| f["type"] == "artifact_updated").await
}

async fn host_status(ws: &mut Socket) -> Value {
    send(ws, json!({"type": "subscribe_host_status", "subId": "hs"})).await;
    next_where(ws, |f| f["type"] == "host_status" && f["subId"] == "hs").await
}

#[tokio::test]
async fn host_status_advertises_artifacts_only_with_the_store_open() {
    for on in [false, true] {
        let (_dir, host) = open(on).await;
        let (server, mut ws) = ui_socket(&host).await;
        let status = host_status(&mut ws).await;
        assert_eq!(
            status.get("remoteArtifacts").cloned(),
            on.then_some(json!(true))
        );
        assert_eq!(
            status.get("artifacts").cloned(),
            on.then_some(json!(true)),
            "{on}"
        );
        if !on {
            send(
                &mut ws,
                json!({"type": "subscribe_artifacts", "subId": "a"}),
            )
            .await;
            let refused = next_where(&mut ws, |f| f["type"] == "error").await;
            assert_eq!(refused["code"], "not_available", "{refused}");
            assert_eq!(refused["subId"], "a", "{refused}");
        }
        shutdown(&server, &host).await;
    }
}

#[tokio::test]
async fn subscribers_get_each_committed_change_and_older_clients_get_nothing_new() {
    let (_dir, host) = open(true).await;
    let (url, server) = serve(&host).await;
    // An older client: it knows host_status and never sends subscribe_artifacts.
    let mut old = connect(&url).await;
    host_status(&mut old).await;
    let mut new = connect(&url).await;
    send(
        &mut new,
        json!({"type": "subscribe_artifacts", "subId": "a"}),
    )
    .await;
    // A connection handles its frames in order and takes the artifact receiver while it handles
    // subscribe_artifacts, so once a later answer arrives the subscription is live (no sleep).
    host_status(&mut new).await;

    let create = json!({"title":"Status","kind":"html","text":"<p>1</p>","clientRequestId":"ws-1"});
    let made = call(&host, "artifact.create", create.clone()).await;
    let id = made["artifact"]["artifactId"].as_str().unwrap().to_owned();
    let created = next_update(&mut new).await;
    assert_eq!(created["subId"], "a");
    assert_eq!(created["artifact"]["artifactId"], id.as_str());
    assert_eq!(created["artifact"]["latestVersion"], 1);
    assert!(created.get("deleted").is_none());

    // A replayed write commits nothing and announces nothing.
    assert_eq!(
        call(&host, "artifact.create", create).await["replayed"],
        true
    );
    call(
        &host,
        "artifact.update",
        json!({"artifactId":id,"expectedVersion":1,"text":"<p>2</p>","clientRequestId":"ws-2"}),
    )
    .await;
    let updated = next_update(&mut new).await;
    assert_eq!(
        updated["artifact"]["latestVersion"], 2,
        "no frame for the replay"
    );
    // Reads announce nothing either.
    call(&host, "artifact.read", json!({"artifactId": id})).await;
    call(
        &host,
        "artifact.delete",
        json!({"artifactId":id,"expectedVersion":2,"clientRequestId":"ws-3"}),
    )
    .await;
    let deleted = next_update(&mut new).await;
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["artifact"]["artifactId"], id.as_str());
    let rest = drain(&mut new, Duration::from_millis(300)).await;
    assert!(
        rest.iter().all(|f| f["type"] != "artifact_updated"),
        "one frame per committed change: {rest:?}"
    );

    // The older client saw none of it.
    let frames = drain(&mut old, Duration::from_millis(500)).await;
    assert!(
        frames.iter().all(|f| f["type"] != "artifact_updated"),
        "{frames:?}"
    );
    shutdown(&server, &host).await;
}

async fn assert_replay(ws: &mut Socket, frame: &Value) {
    let replay = command(ws, frame.clone()).await;
    assert_eq!(
        replay["value"]["artifactWrite"]["replayed"], true,
        "{replay}"
    );
}

async fn query(ws: &mut Socket, req: &str, mut filters: Value) -> Value {
    filters["type"] = json!("artifact_query");
    keyed(ws, req, filters).await
}

async fn keyed(ws: &mut Socket, req: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req);
    frame["clientRequestId"] = json!(req);
    command(ws, frame).await
}

async fn command(ws: &mut Socket, frame: Value) -> Value {
    let req = frame["reqId"].as_str().unwrap().to_owned();
    send(ws, frame).await;
    next_where(ws, |f| f["type"] == "command_result" && f["reqId"] == req).await
}

#[tokio::test]
async fn ui_lifecycle_changes_publish_and_reject_stale_versions() {
    let (dir, host) = open(true).await;
    let (server, mut ws, mut feed) =
        with_feed(&host, json!({"type":"subscribe_artifacts","subId":"a"})).await;
    let made = command(&mut ws, json!({"type":"artifact_create","reqId":"c","clientRequestId":"c","title":"A","kind":"html","text":"old"})).await;
    let id = created_id(&made);
    next_update(&mut feed).await;
    let renamed = command(&mut ws, json!({"type":"artifact_rename","reqId":"r","clientRequestId":"r","artifactId":id,"title":" B "})).await;
    assert_eq!(
        renamed["value"]["artifactDetail"]["artifact"]["title"], "B",
        "{renamed}"
    );
    assert_eq!(next_update(&mut feed).await["artifact"]["title"], "B");
    let starred = command(&mut ws, json!({"type":"artifact_set_starred","reqId":"s","clientRequestId":"s","artifactId":id,"starred":true})).await;
    assert_eq!(
        starred["value"]["artifactDetail"]["artifact"]["starred"], true,
        "{starred}"
    );
    assert_eq!(next_update(&mut feed).await["artifact"]["starred"], true);
    let updated = command(&mut ws, json!({"type":"artifact_update","reqId":"u","clientRequestId":"u","artifactId":id,"expectedVersion":1,"text":"new"})).await;
    assert_eq!(
        updated["value"]["artifactWrite"]["version"]["version"], 2,
        "{updated}"
    );
    next_update(&mut feed).await;
    let stale_update = command(&mut ws, json!({"type":"artifact_update","reqId":"stale-update","clientRequestId":"stale-update","artifactId":id,"expectedVersion":1,"text":"stale"})).await;
    assert_reason(&stale_update, "version_conflict");
    let stale = command(&mut ws, json!({"type":"artifact_delete","reqId":"d1","clientRequestId":"d1","artifactId":id,"expectedVersion":1})).await;
    assert_reason(&stale, "version_conflict");
    let db = rusqlite::Connection::open(dir.path().join("artifacts/artifacts.sqlite")).unwrap();
    db.execute(
        "UPDATE artifact_versions SET hold_count = 1 WHERE artifact_id = ?1 AND version = 1",
        [id],
    )
    .unwrap();
    let held = command(&mut ws, json!({"type":"artifact_delete","reqId":"held","clientRequestId":"held","artifactId":id,"expectedVersion":2})).await;
    assert_eq!(held["ok"], false, "{held}");
    db.execute(
        "UPDATE artifact_versions SET hold_count = 0 WHERE artifact_id = ?1 AND version = 1",
        [id],
    )
    .unwrap();
    let deleted = command(&mut ws, json!({"type":"artifact_delete","reqId":"d2","clientRequestId":"d2","artifactId":id,"expectedVersion":2})).await;
    assert_eq!(
        deleted["value"]["artifactDeleted"]["artifact"]["artifactId"], id,
        "{deleted}"
    );
    assert_eq!(next_update(&mut feed).await["deleted"], true);
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn ui_artifact_commands_use_the_store_ledger_and_publish_commits() {
    let (_dir, host) = open(true).await;
    host.set_machine(goat2_contracts::MachineRef {
        node_id: "local".into(),
        name: "Local".into(),
    });
    let (server, mut ws, mut feed) = with_feed(&host, json!({"type":"subscribe_artifacts","subId":"a","machine":{"nodeId":"local","name":"Local"}})).await;
    let create = json!({"type":"artifact_create","reqId":"c","clientRequestId":"ui-create","title":"A","kind":"html","text":"old","projectId":"p","threadId":"thr_ws"});
    let made = command(&mut ws, create.clone()).await;
    assert_eq!(made["ok"], true, "{made}");
    let id = created_id(&made).to_owned();
    assert_eq!(made["value"]["artifactWrite"]["artifact"]["projectId"], "p");
    let update = next_update(&mut feed).await;
    assert_eq!(update["artifact"]["latestVersion"], 1);
    assert_replay(&mut ws, &create).await;
    let mut conflict = create;
    conflict["text"] = json!("other");
    let conflict = command(&mut ws, conflict).await;
    assert_reason(&conflict, "idempotency_conflict");
    let list = command(
        &mut ws,
        json!({"type":"artifact_list","reqId":"list","clientRequestId":"read-key","projectId":"p","machine":{"nodeId":"local","name":"Local"}}),
    )
    .await;
    assert_eq!(
        list["value"]["artifactList"]["artifacts"][0]["artifactId"],
        id
    );
    call(
        &host,
        "artifact.update",
        json!({"artifactId":id,"expectedVersion":1,"text":"new","clientRequestId":"mcp-update"}),
    )
    .await;
    let updated = next_update(&mut feed).await;
    assert_eq!(
        updated["artifact"]["latestVersion"], 2,
        "replay must not publish"
    );
    let detail = command(
        &mut ws,
        json!({"type":"artifact_get","reqId":"get","clientRequestId":"read-key","artifactId":id}),
    )
    .await;
    assert_eq!(
        detail["value"]["artifactDetail"]["versions"][0]["version"], 2,
        "{detail}"
    );
    let restore = json!({"type":"artifact_restore","reqId":"restore","clientRequestId":"ui-restore","artifactId":id,"version":1,"expectedVersion":2});
    let restored = command(&mut ws, restore.clone()).await;
    assert_eq!(
        restored["value"]["artifactWrite"]["version"]["version"], 3,
        "{restored}"
    );
    assert_eq!(
        restored["value"]["artifactWrite"]["version"]["change"],
        "restore"
    );
    let update = next_update(&mut feed).await;
    assert_eq!(update["artifact"]["latestVersion"], 3);
    assert_eq!(
        command(&mut ws, restore.clone()).await["value"]["artifactWrite"]["replayed"],
        true
    );
    let mut stale = restore;
    stale["clientRequestId"] = json!("stale");
    let stale = command(&mut ws, stale).await;
    assert_reason(&stale, "version_conflict");
    let read = command(&mut ws, json!({"type":"artifact_read_text","reqId":"read","clientRequestId":"read-key","artifactId":id})).await;
    assert_eq!(read["value"]["artifactText"]["text"], "old", "{read}");
    assert!(
        drain(&mut feed, Duration::from_millis(300))
            .await
            .iter()
            .all(|f| f["type"] != "artifact_updated")
    );
    let remote = command(&mut ws, json!({"type":"artifact_list","reqId":"remote","clientRequestId":"remote","machine":{"nodeId":"other","name":"Other"}})).await;
    assert_reason(&remote, "not_available");
    send(&mut feed, json!({"type":"subscribe_artifacts","subId":"remote","machine":{"nodeId":"other","name":"Other"}})).await;
    let refused = next_where(&mut feed, |f| {
        f["type"] == "error" && f["subId"] == "remote"
    })
    .await;
    assert_eq!(refused["code"], "not_available");
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn the_library_answers_pages_counts_and_changes() {
    let (_dir, host) = open(true).await;
    let (server, mut ws, mut feed) =
        with_feed(&host, json!({"type":"subscribe_artifacts","subId":"a"})).await;
    let mut ids = Vec::new();
    for (n, title) in ["배포 보고서", "Release plan"].iter().enumerate() {
        let made = command(&mut ws, json!({"type":"artifact_create","reqId":format!("c{n}"),"clientRequestId":format!("c{n}"),"title":title,"kind":"markdown","text":format!("# {title}"),"projectId":"p"})).await;
        assert_eq!(made["ok"], true, "{made}");
        next_update(&mut feed).await;
        ids.push(made["value"]["artifactWrite"]["artifact"].clone());
    }
    let id = &ids[0]["artifactId"];
    let page = query(&mut ws, "q1", json!({"query":"배포"})).await;
    let page = &page["value"]["artifactQuery"];
    assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(&page["items"][0]["artifactId"], id);
    assert!(page["revision"].as_u64().unwrap() > 0);
    let first = query(&mut ws, "q2", json!({"sort":"title","limit":1})).await;
    let cursor = first["value"]["artifactQuery"]["nextCursor"].clone();
    let next = query(
        &mut ws,
        "q3",
        json!({"sort":"title","limit":1,"cursor":cursor}),
    )
    .await;
    assert_eq!(
        &next["value"]["artifactQuery"]["items"][0]["artifactId"], id,
        "{next}"
    );
    let wrong = query(&mut ws, "q4", json!({"sort":"created","cursor":cursor})).await;
    assert_reason(&wrong, "invalid_request");

    for (n, change) in [
        json!({"type":"artifact_set_archived","artifactId":id,"archived":true}),
        json!({"type":"artifact_set_purpose","artifactId":id,"purpose":"report"}),
        json!({"type":"artifact_mark_opened","artifactId":id}),
    ]
    .into_iter()
    .enumerate()
    {
        let changed = keyed(&mut ws, &format!("w{n}"), change).await;
        assert_eq!(changed["ok"], true, "{changed}");
        let event = next_update(&mut feed).await;
        assert_eq!(
            event["artifact"],
            changed["value"]["artifactDetail"]["artifact"]
        );
        assert_eq!(event["artifact"]["updatedAtMs"], ids[0]["updatedAtMs"]);
    }
    let facets = keyed(
        &mut ws,
        "f",
        json!({"type":"artifact_facets","view":"archived"}),
    )
    .await;
    let facets = &facets["value"]["artifactFacets"];
    assert_eq!(facets["total"], 1, "{facets}");
    assert_eq!(facets["byView"][0], json!({"value":"all","count":1}));
    assert_eq!(facets["byPurpose"], json!([{"value":"report","count":1}]));
    let previews = keyed(
        &mut ws,
        "p",
        json!({"type":"artifact_previews","versionIds":[ids[0]["latestVersionId"]]}),
    )
    .await;
    assert_eq!(
        previews["value"]["artifactPreviews"]["previews"][0]["text"], "# 배포 보고서",
        "{previews}"
    );
    let content = query(&mut ws, "content", json!({"query":"plan","in":"content"})).await;
    let content = &content["value"]["artifactQuery"];
    assert_eq!(content["items"].as_array().unwrap().len(), 1, "{content}");
    assert_eq!(content["items"][0]["artifactId"], ids[1]["artifactId"]);
    assert!(content.get("indexing").is_none(), "{content}");
    // The older list keeps showing every artifact.
    let list = keyed(&mut ws, "l", json!({"type":"artifact_list"})).await;
    assert_eq!(
        list["value"]["artifactList"]["artifacts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn the_storage_limit_setting_reaches_the_open_store() {
    let (_dir, host) = open(true).await;
    let limit = || host.artifact_store().unwrap().byte_limits().0;
    assert_eq!(limit(), 10 << 30);
    let (server, mut ws) = ui_socket(&host).await;
    let set = command(&mut ws, json!({"type":"update_settings","reqId":"s","clientRequestId":"s","artifactStorageLimitGiB":3})).await;
    assert_eq!(set["ok"], true, "{set}");
    assert_eq!(limit(), 3 << 30);
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn ui_artifact_commands_refuse_when_disabled() {
    let (_dir, host) = open(false).await;
    let (server, mut ws) = ui_socket(&host).await;
    for frame in [
        json!({"type":"artifact_list"}),
        json!({"type":"artifact_get","artifactId":"art_00000000000000000000000000000000"}),
        json!({"type":"artifact_query"}),
        json!({"type":"artifact_mark_opened","artifactId":"art_00000000000000000000000000000000"}),
        json!({"type":"artifact_read_text","artifactId":"art_00000000000000000000000000000000"}),
        json!({"type":"artifact_create","title":"a","kind":"html","text":"a"}),
        json!({"type":"artifact_promote","threadId":"t","path":"a"}),
        json!({"type":"artifact_restore","artifactId":"art_00000000000000000000000000000000","version":1,"expectedVersion":1}),
    ] {
        let result = keyed(&mut ws, "off", frame).await;
        assert_reason(&result, "artifacts_disabled");
    }
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn ui_promote_uses_the_thread_workspace_boundary() {
    let (host, fake, _data) = make_host_with_artifacts().await;
    let (workspace, thread) = workspace_thread(&host, &fake).await;
    let file = workspace.path().join("report.md");
    std::fs::write(&file, "hello").unwrap();
    let (server, mut ws) = ui_socket(&host).await;
    let request = json!({"type":"artifact_promote","reqId":"promote","clientRequestId":"promote","threadId":thread,"path":file.display().to_string()});
    let made = command(&mut ws, request.clone()).await;
    assert_eq!(
        made["value"]["artifactWrite"]["artifact"]["origin"], "imported",
        "{made}"
    );
    assert_eq!(
        made["value"]["artifactWrite"]["artifact"]["kind"],
        "markdown"
    );
    std::fs::write(&file, "changed").unwrap();
    assert_replay(&mut ws, &request).await;
    let mut conflicting_thread = request;
    conflicting_thread["threadId"] = json!("other-thread");
    let refused = command(&mut ws, conflicting_thread).await;
    assert_reason(&refused, "idempotency_conflict");
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn ui_save_to_workspace_checks_the_path_and_overwrite() {
    let (host, fake, _data) = make_host_with_artifacts().await;
    let (workspace, thread) = workspace_thread(&host, &fake).await;
    let (server, mut ws) = ui_socket(&host).await;
    let made = command(&mut ws, json!({"type":"artifact_create","reqId":"c","clientRequestId":"c","title":"A","kind":"markdown","text":"hello"})).await;
    let id = created_id(&made);
    let save = |path: &str, overwrite| json!({"type":"artifact_save_to_workspace","reqId":"s","clientRequestId":"s","artifactId":id,"threadId":thread,"path":path,"overwrite":overwrite});
    for path in ["../escape", "/absolute", ".git/config"] {
        assert_eq!(
            command(&mut ws, save(path, false)).await["ok"],
            false,
            "{path}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(workspace.path(), workspace.path().join("link")).unwrap();
        assert_eq!(
            command(&mut ws, save("link/file", false)).await["ok"],
            false
        );
    }
    let written = command(&mut ws, save("nested/file.md", false)).await;
    assert_eq!(written["value"]["artifactSaved"]["bytes"], 5, "{written}");
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("nested/file.md")).unwrap(),
        "hello"
    );
    let conflict = command(&mut ws, save("nested/file.md", false)).await;
    assert_reason(&conflict, "file_exists");
    let overwritten = command(&mut ws, save("nested/file.md", true)).await;
    assert_eq!(
        overwritten["value"]["artifactSaved"]["overwritten"], true,
        "{overwritten}"
    );
    shutdown(&server, &host).await;
}

#[tokio::test]
async fn ui_artifact_version_pins_publish_and_enforce_cap() {
    let (_dir, host) = open(true).await;
    let (server, mut ws, mut feed) =
        with_feed(&host, json!({"type":"subscribe_artifacts","subId":"pins"})).await;
    let made = command(&mut ws, json!({"type":"artifact_create","reqId":"create","clientRequestId":"create","title":"A","kind":"markdown","text":"one"})).await;
    let id = created_id(&made).to_owned();
    next_update(&mut feed).await;
    let pin = |version, pinned| json!({"type":"artifact_set_pinned","reqId":"pin","clientRequestId":"pin","artifactId":id,"version":version,"pinned":pinned});
    let pinned = command(&mut ws, pin(1, true)).await;
    assert_eq!(
        pinned["value"]["artifactDetail"]["versions"][0]["pinned"], true,
        "{pinned}"
    );
    next_update(&mut feed).await;
    let unpinned = command(&mut ws, pin(1, false)).await;
    assert_eq!(
        unpinned["value"]["artifactDetail"]["versions"][0]["pinned"], false,
        "{unpinned}"
    );
    next_update(&mut feed).await;
    let missing = command(&mut ws, pin(999, true)).await;
    assert_reason(&missing, "not_found");
    // The artifact has no maker thread, so over MCP only a thread of the owner that exists here may update it.
    let started = command(&mut ws, json!({"type":"start_thread","reqId":"thread","clientRequestId":"thread","kind":"user","title":"Editor","modelSelection":{"instanceId":"codex","model":"test-model"}})).await;
    let editor = Caller {
        thread_id: ThreadId::new(started["value"]["threadId"].as_str().expect("a thread id")),
        ..caller()
    };
    for version in 1..=25 {
        if version > 1 {
            call_as(&host, &editor, "artifact.update", json!({"artifactId":id,"expectedVersion":version-1,"text":format!("version {version}"),"clientRequestId":format!("update-{version}")})).await;
        }
        let result = command(&mut ws, pin(version, true)).await;
        assert_eq!(result["ok"], true, "{result}");
    }
    call_as(&host, &editor, "artifact.update", json!({"artifactId":id,"expectedVersion":25,"text":"version 26","clientRequestId":"update-26"})).await;
    let refused = command(&mut ws, pin(26, true)).await;
    assert_reason(&refused, "pinned_version_limit_exceeded");
    shutdown(&server, &host).await;
}
