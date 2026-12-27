//! S5c-C1b: a client learns whether a host runs the bot model policy before it sends a one-reply
//! model override: `host_status.botModelPolicy` on the UI socket and `bot_model_policy/1` in the
//! mesh hello, both only with the policy on; a host with it off refuses the override.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BOT_MODEL_POLICY_CAPABILITY, ClientFrame, ModelSelection};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn open(bot_model_policy: Option<bool>) -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    opts.bot_model_policy = bot_model_policy;
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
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

fn advertises(host: &Host) -> bool {
    goat2_host::ws::peer::hello_for_host(host)
        .capabilities
        .iter()
        .any(|c| c == BOT_MODEL_POLICY_CAPABILITY)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_policy_is_advertised_only_when_it_is_on_and_an_off_host_refuses_overrides() {
    let (_on_dir, on) = open(Some(true)).await;
    assert!(on.bot_model_policy());
    assert_eq!(host_status(&on).await["botModelPolicy"], json!(true));
    assert!(advertises(&on));
    on.shutdown().await;

    let (_off_dir, off) = open(Some(false)).await;
    assert!(!off.bot_model_policy());
    let status = host_status(&off).await;
    assert!(status.get("botModelPolicy").is_none(), "{status}");
    assert!(!advertises(&off));
    let thread = off
        .command(
            serde_json::from_value(json!({
                "type": "start_thread", "reqId": "s", "clientRequestId": "s", "kind": "user",
                "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"}
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let refused = off
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            quoted_message: None,
            client_request_id: "ov".into(),
            thread_id: thread.clone(),
            text: "hello".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: Some(Box::new(goat2_contracts::ReplyModelOverride {
                selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.2-astra".into(),
                    options: None,
                },
                consent: None,
            })),
        })
        .await
        .expect_err("refused, never ignored");
    assert_eq!(refused.reason, "not_available");
    off.shutdown().await;
}
