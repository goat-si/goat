//! The host opens its thread boards over `<dataDir>/threads` lazily: no board folder exists until a
//! board is created, and a created board outlives the host.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{BoardId, BoardTrustPartition, ThreadId};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardService, BoardTool, dispatch_tool,
};
use serde_json::json;

use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use crate::test_store::{created, filler};

fn open_host(dir: &Path) -> Host {
    let (store, _) = LaneAStore::open_unsynced(dir).unwrap();
    Host::open(
        HostOptions::new(dir.to_owned(), 1, "test".into(), dir.display().to_string()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn board_dirs(threads: &Path) -> Vec<String> {
    std::fs::read_dir(threads)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path().join("board");
            path.exists().then(|| path.display().to_string())
        })
        .collect()
}

#[tokio::test]
async fn host_boards_open_lazily_and_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
        for n in 0..20 {
            let id = format!("thread-{n}").into();
            store.create(&id, created()).unwrap();
            store.append(&id, filler(1)).unwrap();
        }
        store.flush().unwrap();
    }
    let threads = dir.path().join("threads");
    let owner = ThreadId::new("thread-3");
    let board = BoardId::for_owner(&owner);

    let host = open_host(dir.path());
    // The runtime is rooted at the thread store's own folder.
    assert_eq!(host.board().threads_root(), threads.as_path());
    assert!(threads.join("thread-3").is_dir());
    assert!(
        board_dirs(&threads).is_empty(),
        "Host::open created a board folder"
    );
    let none = host
        .board()
        .service()
        .summary(&BoardCaller::Person, &board)
        .await;
    assert_eq!(none, Ok(None));
    assert!(
        board_dirs(&threads).is_empty(),
        "reading a missing board created it"
    );

    host.board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    dispatch_tool(
        host.board().service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": "Survive the restart.", "clientRequestId": "r1"}),
    )
    .await
    .unwrap();
    assert_eq!(
        board_dirs(&threads),
        vec![threads.join("thread-3/board").display().to_string()]
    );
    host.shutdown().await;
    drop(host);

    let host = open_host(dir.path());
    let read = dispatch_tool(
        host.board().service_dyn().as_ref(),
        &BoardCaller::personal_thread(owner),
        BoardTool::Read,
        json!({"boardId": board}),
    )
    .await
    .unwrap();
    assert!(
        read["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["text"] == json!("Survive the restart."))
    );
    host.shutdown().await;
}
