//! P1 "Delete dialogs promise recovery when the host has soft delete off": `host_status` says
//! whether a person's delete keeps a 7-day recovery receipt (`softDeleteReceipts`), and the delete
//! itself does what the status says, so web and phone dialogs can word it before they ask.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn open(soft_delete_receipts: Option<bool>) -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    opts.soft_delete_receipts = soft_delete_receipts;
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    });
    let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.start(&[]).await.unwrap();
    (dir, host)
}

/// The first `host_status` frame a UI connection gets.
async fn host_status(host: &Host) -> Value {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"hs"}).to_string(),
    ))
    .await
    .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                panic!("the connection closed before host_status");
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "host_status" && frame["subId"] == "hs" {
                break frame;
            }
        }
    })
    .await
    .expect("host_status arrives");
    server.abort();
    status
}

/// Starts a thread and deletes it as a person does; true when the delete kept a recovery receipt.
async fn delete_keeps_receipt(host: &Host, key: &str) -> bool {
    let id = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("start-{key}"),
            client_request_id: format!("start-{key}"),
            kind: ThreadKind::User,
            title: Some("Delete me".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deleted = host
        .command(ClientFrame::DeleteThread {
            req_id: format!("delete-{key}"),
            client_request_id: format!("delete-{key}"),
            thread_id: id.clone(),
            machine: None,
        })
        .await
        .unwrap();
    assert!(host.store().card(&id).is_none(), "the thread is gone");
    deleted.delete_receipt.is_some()
}

#[tokio::test]
async fn host_status_says_whether_a_delete_is_permanent_and_the_delete_agrees() {
    let (_off_dir, off) = open(Some(false)).await;
    let status = host_status(&off).await;
    assert_eq!(status["softDeleteReceipts"], false, "{status}");
    assert!(!delete_keeps_receipt(&off, "off").await);
    off.shutdown().await;

    let (_on_dir, on) = open(Some(true)).await;
    let status = host_status(&on).await;
    assert_eq!(status["softDeleteReceipts"], true, "{status}");
    // This host also forwards delete and archive of another machine's thread (item 2).
    assert_eq!(status["remoteDeleteArchive"], true, "{status}");
    assert!(delete_keeps_receipt(&on, "on").await);
    on.shutdown().await;
}

#[tokio::test]
async fn host_status_advertises_limit_recovery_commands() {
    let (_dir, host) = open(None).await;
    let status = host_status(&host).await;
    assert_eq!(status["limitRecoveryCommands"], json!(true));
    host.shutdown().await;
}
