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

    // A file uploaded to the owner thread the way the composer uploads it (stored as
    // `blobs/<id>.txt`) can ride on a post; a handle the thread never uploaded cannot.
    let uploads = host.inner.files.uploads().clone();
    let request = goat2_contracts::attachment_upload::AttachmentUploadRequest::File {
        name: "notes.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: 5,
    };
    let url = uploads.create(Some(&owner), "board-up", request).unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let uploaded = uploads
        .clone()
        .put(token, Some(5), axum::body::Body::from("notes"))
        .await
        .unwrap();
    assert_eq!(
        uploaded.blob.unwrap().path,
        format!("blobs/{}.txt", url.attachment_id)
    );
    let posted = dispatch_tool(
        host.board().service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": "Notes attached.", "clientRequestId": "r2", "attachmentIds": [url.attachment_id]}),
    )
    .await
    .unwrap();
    assert_eq!(posted["event"]["attachmentIds"], json!([url.attachment_id]));
    let refused = dispatch_tool(
        host.board().service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": "Unknown.", "clientRequestId": "r3", "attachmentIds": ["att_never"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused.code(),
        goat2_contracts::BoardErrorCode::AttachmentRejected
    );
    assert_eq!(
        board_dirs(&threads),
        vec![threads.join("thread-3/board").display().to_string()]
    );
    // The upload service holds the thread store: let go of this test's handle too.
    drop(uploads);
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
