//! The host opens its thread boards over `<dataDir>/threads` lazily: no board folder exists until a
//! board is created, and a created board outlives the host. Files uploaded to the owner thread ride
//! on posts, and a posted upload is kept from the upload sweep.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
use goat2_contracts::{
    BoardErrorCode, attachment_upload::AttachmentUploadRequest,
    limits::PENDING_ATTACHMENT_MAX_AGE_MS,
};
use goat2_contracts::{BoardId, BoardTrustPartition, ThreadId};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardService, BoardServiceResult, BoardTool,
    dispatch_tool,
};
use serde_json::{Value, json};

#[cfg(unix)]
use crate::assets::uploads::AttachmentUploads;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use crate::test_store::{created, filler};

fn open_host(dir: &Path, upload_clock: Option<Arc<AtomicU64>>) -> Host {
    let (store, _) = LaneAStore::open_unsynced(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_owned(), 1, "test".into(), dir.display().to_string());
    opts.upload_clock = upload_clock
        .map(|now| Arc::new(move || now.load(Ordering::SeqCst)) as crate::assets::uploads::Clock);
    Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

/// A data dir with 20 threads, and the owner thread's board id.
fn seeded() -> (tempfile::TempDir, ThreadId, BoardId) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    for n in 0..20 {
        let id = format!("thread-{n}").into();
        store.create(&id, created()).unwrap();
        store.append(&id, filler(1)).unwrap();
    }
    store.flush().unwrap();
    let owner = ThreadId::new("thread-3");
    let board = BoardId::for_owner(&owner);
    (dir, owner, board)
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

async fn create_board(host: &Host, owner: &ThreadId) {
    host.board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
}

async fn post(
    host: &Host,
    board: &BoardId,
    text: &str,
    attachments: &[&str],
) -> BoardServiceResult<Value> {
    dispatch_tool(
        host.board().service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": text, "clientRequestId": text, "attachmentIds": attachments}),
    )
    .await
}

/// Uploads `bytes` to `thread` the way the composer does (create, then PUT): its id.
#[cfg(unix)]
async fn upload(
    uploads: &Arc<AttachmentUploads>,
    thread: &ThreadId,
    name: &str,
    bytes: &str,
) -> String {
    let request = AttachmentUploadRequest::File {
        name: name.into(),
        mime_type: "text/plain".into(),
        size_bytes: bytes.len() as u64,
    };
    let url = uploads.create(Some(thread), name, request).unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let uploaded = uploads
        .clone()
        .put(
            token,
            Some(bytes.len() as u64),
            axum::body::Body::from(bytes.to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(
        uploaded.blob.unwrap().path,
        format!("blobs/{}.txt", url.attachment_id)
    );
    url.attachment_id
}

#[tokio::test]
async fn host_boards_open_lazily_and_persist_across_reopen() {
    let (dir, owner, board) = seeded();
    let threads = dir.path().join("threads");

    let host = open_host(dir.path(), None);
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

    create_board(&host, &owner).await;
    post(&host, &board, "Survive the restart.", &[])
        .await
        .unwrap();
    assert_eq!(
        board_dirs(&threads),
        vec![threads.join("thread-3/board").display().to_string()]
    );
    host.shutdown().await;
    drop(host);

    let host = open_host(dir.path(), None);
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

/// Unix only: elsewhere board posts admit no attachment (no link-free open).
#[cfg(unix)]
#[tokio::test]
async fn posted_uploads_survive_the_sweep_and_a_restart() {
    let (dir, owner, board) = seeded();
    let blobs = dir.path().join("threads/thread-3/blobs");
    let start = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let now = Arc::new(AtomicU64::new(start));
    let host = open_host(dir.path(), Some(now.clone()));
    create_board(&host, &owner).await;
    let uploads = host.inner.files.uploads().clone();
    let posted = upload(&uploads, &owner, "posted.txt", "notes").await;
    let unposted = upload(&uploads, &owner, "unposted.txt", "draft").await;
    let refused = upload(&uploads, &owner, "refused.txt", "other").await;
    let secret = format!("token = ghp_{}", "A1b2C3d4E5".repeat(4));
    let secret = upload(&uploads, &owner, "secret.txt", &secret).await;

    let event = post(&host, &board, "Notes attached.", &[&posted])
        .await
        .unwrap();
    assert_eq!(event["event"]["attachmentIds"], json!([posted]));
    // Refused after its uploads were held (the secret file fails admission): the hold is given back.
    let error = post(&host, &board, "Two files.", &[&refused, &secret])
        .await
        .unwrap_err();
    assert_eq!(error.code(), BoardErrorCode::AttachmentRejected);
    let error = post(&host, &board, "Unknown.", &["att_never"])
        .await
        .unwrap_err();
    assert_eq!(error.code(), BoardErrorCode::AttachmentRejected);

    now.fetch_add(PENDING_ATTACHMENT_MAX_AGE_MS + 60_000, Ordering::SeqCst);
    let report = uploads.sweep();
    assert_eq!(
        report.uploads, 3,
        "the unposted and refused uploads are swept"
    );
    assert!(
        blobs.join(format!("{posted}.txt")).is_file(),
        "a posted upload is kept"
    );
    for gone in [&unposted, &refused, &secret] {
        assert!(
            !blobs.join(format!("{gone}.txt")).exists(),
            "{gone} should be swept"
        );
    }

    // The upload service holds the thread store: let go of this test's handle too.
    drop(uploads);
    host.shutdown().await;
    drop(host);
    let host = open_host(dir.path(), Some(now));
    assert_eq!(host.inner.files.uploads().sweep().uploads, 0);
    assert!(blobs.join(format!("{posted}.txt")).is_file());
    let read = dispatch_tool(
        host.board().service().as_ref(),
        &BoardCaller::Person,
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
            .any(|event| event["attachmentIds"] == json!([posted]))
    );
    host.shutdown().await;
}
