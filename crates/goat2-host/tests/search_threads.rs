//! The `search_threads` frame on a real host (P5-S): its clientRequestId is a reserved read.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;

use goat2_contracts::{ClientFrame, HostFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::search::SearchIndex;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "start".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("kittiwake colony".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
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
    .unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    index.rebuild(&*WsHost::store(&host)).unwrap();
    host.set_search(index);
    (host, dir)
}

async fn search(host: &Host, req: &str, key: &str, query: &str) -> serde_json::Value {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "search_threads", "reqId": req, "clientRequestId": key, "query": query,
    }))
    .unwrap();
    let Ok(taken) = goat2_host::search::ws::take_frame(frame) else {
        panic!("not a search_threads frame");
    };
    let reply: HostFrame = goat2_host::search::ws::serve(host, taken).await;
    serde_json::to_value(reply).unwrap()
}

#[tokio::test]
async fn a_search_key_is_reserved_with_its_arguments_and_an_identical_repeat_searches_again() {
    let (host, _dir) = host().await;
    let first = search(&host, "r1", "k", "kittiwake").await;
    assert_eq!(first["value"]["searchThreads"]["total"], 1, "{first}");
    // The same key and arguments: searched again, never replayed (a thread made since is found).
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "start2".into(),
        client_request_id: "start2".into(),
        kind: ThreadKind::User,
        title: Some("second kittiwake".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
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
    .unwrap();
    // This test's store is not wrapped for live indexing: refill the index from the folders.
    host.search_index()
        .unwrap()
        .rebuild(&*WsHost::store(&host))
        .unwrap();
    let again = search(&host, "r2", "k", "kittiwake").await;
    assert_eq!(again["reqId"], "r2", "{again}");
    assert_eq!(again["value"]["searchThreads"]["total"], 2, "{again}");
    // Other arguments under the same key: idempotency_conflict.
    let other = search(&host, "r3", "k", "colony").await;
    assert_eq!(
        (other["ok"].as_bool(), other["error"]["reason"].as_str()),
        (Some(false), Some("idempotency_conflict")),
        "{other}"
    );
    // A key a command already used: idempotency_conflict too.
    let used = search(&host, "r4", "start", "kittiwake").await;
    assert_eq!(used["error"]["reason"], "idempotency_conflict", "{used}");
}
