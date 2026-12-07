//! GOAT Artifacts P1-B socket capability on the live host (AGENTS.md: every capability flag has a
//! host-handler test). `host_status.artifacts` (capability `artifacts/1`) follows the store switch;
//! a client that subscribes gets one `artifact_updated` per committed change (never for a replay);
//! an older client that never subscribes gets no new frame type; with the switch off
//! `subscribe_artifacts` answers `not_available`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use goat2_host::api::{Caller, McpHost, SurfaceResult};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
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

async fn call(host: &Host, path: &str, args: Value) -> Value {
    match host.dispatch_extra(&caller(), path, args).await.unwrap() {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{path}: {other:?}"),
    }
}

async fn host_status(ws: &mut Socket) -> Value {
    send(ws, json!({"type": "subscribe_host_status", "subId": "hs"})).await;
    next_where(ws, |f| f["type"] == "host_status" && f["subId"] == "hs").await
}

#[tokio::test]
async fn host_status_advertises_artifacts_only_with_the_store_open() {
    for on in [false, true] {
        let (_dir, host) = open(on).await;
        let (url, server) = serve(&host).await;
        let mut ws = connect(&url).await;
        let status = host_status(&mut ws).await;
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
        server.abort();
        host.shutdown().await;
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
    let created = next_where(&mut new, |f| f["type"] == "artifact_updated").await;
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
    let updated = next_where(&mut new, |f| f["type"] == "artifact_updated").await;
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
    let deleted = next_where(&mut new, |f| f["type"] == "artifact_updated").await;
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
    server.abort();
    host.shutdown().await;
}
