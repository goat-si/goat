//! Deleting a thread that has a board (#7234): the host closes the board's files first, so the thread
//! folder can go on Windows too, live and right after a restart, with and without a recovery
//! snapshot. Threads still waiting on that board are told it is gone, and a board nobody uses is not
//! kept open.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BoardEventKind, BoardId, BoardPostInput, BoardTrustPartition, BoardWaitInput, BoardWaitResult,
    ClientFrame, InputAccepted, LogEvent, ModelSelection, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_ports::board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy as Wake, BoardService, BoardStore,
};

const WAIT: Duration = Duration::from_secs(30);

async fn open(path: &Path, generation: u64, receipts: bool) -> Host {
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled: Vec<ThreadId> = (report.settled.iter())
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let options = HostOptions {
        skills_home_dir: Some(path.join("no-home")),
        soft_delete_receipts: Some(receipts),
        ..HostOptions::new(
            path.to_path_buf(),
            generation,
            "ui-token".into(),
            "/tmp".into(),
        )
    };
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    host
}

/// Runs the first host generation on its own runtime and drops it (a crash), keeping the folder.
fn first_generation<R: Send + 'static>(
    path: &Path,
    f: impl FnOnce(Host) -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send>>
    + Send
    + 'static,
) -> R {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(async move { f(open(&path, 1, false).await).await });
        drop(rt);
        out
    })
    .join()
    .unwrap()
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < WAIT, "timed out waiting for: {what}");
        // discipline-allow: test-fixed-sleep poll interval of a wait bounded by WAIT, never a fixed wait
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_thread(host: &Host, key: &str) -> ThreadId {
    let value = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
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
    value.thread_id.unwrap()
}

fn post_input(owner: &ThreadId, key: &str) -> BoardPostInput {
    BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: BoardId::for_owner(owner),
        kind: BoardEventKind::Progress,
        text: "test".into(),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id: key.into(),
    }
}

/// A thread with a board that holds one post, as `board.post` on the thread's own board leaves it.
async fn thread_with_board(host: &Host, key: &str) -> ThreadId {
    let owner = start_thread(host, key).await;
    host.board()
        .store()
        .create_board(&owner, BoardTrustPartition::Personal, Wake::BoardOnly)
        .unwrap();
    let caller = AuthenticatedPrincipal::personal_thread(owner.clone());
    (host.board().service())
        .post(&caller, post_input(&owner, key))
        .await
        .unwrap();
    owner
}

fn folder(path: &Path, id: &ThreadId) -> std::path::PathBuf {
    path.join("threads").join(id.as_str())
}

async fn assert_deletes(host: &Host, path: &Path, id: &ThreadId) {
    assert!(folder(path, id).join("board/board.jsonl").is_file());
    host.delete_thread(id)
        .await
        .unwrap_or_else(|refusal| panic!("not deleted: {}", refusal.message));
    assert!(host.store().card(id).is_none());
    assert!(!folder(path, id).exists(), "the thread folder is left");
    let board = BoardId::for_owner(id);
    assert!(
        matches!(host.board().store().summary(&board), Ok(None)),
        "the board outlived its thread"
    );
    assert!(
        !folder(path, id).exists(),
        "reading the board made a folder"
    );
}

/// #7234, the shortest report: a new thread posts on its own board once and is deleted.
#[tokio::test]
async fn a_thread_that_used_its_board_is_deleted() {
    for receipts in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let host = open(dir.path(), 1, receipts).await;
        let id = thread_with_board(&host, "live").await;
        assert_deletes(&host, dir.path(), &id).await;
        host.shutdown().await;
    }
}

/// #7234, the first report: an old thread's board is opened again by the restarted host.
#[tokio::test]
async fn a_thread_with_an_old_board_is_deleted_after_a_restart() {
    for receipts in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let id = first_generation(dir.path(), |host| {
            Box::pin(async move { thread_with_board(&host, "old").await })
        });
        let host = open(dir.path(), 2, receipts).await;
        // As the start's reconciliation does: the board is open when the delete comes.
        let board = BoardId::for_owner(&id);
        assert!(host.board().store().summary(&board).unwrap().is_some());
        assert_deletes(&host, dir.path(), &id).await;
        host.shutdown().await;
    }
}

/// The thread that has a wait parked on `owner`'s board, until `timeout_ms`.
async fn park(host: &Host, owner: &ThreadId, waiter: &ThreadId, timeout_ms: u64) {
    let board_id = BoardId::for_owner(owner);
    let summary = host.board().store().summary(&board_id).unwrap().unwrap();
    let input = BoardWaitInput {
        board_id,
        epoch: summary.epoch,
        after_seq: summary.high_water,
        filter: Default::default(),
        timeout_ms: Some(timeout_ms),
        until_answer_to: None,
    };
    let caller = AuthenticatedPrincipal::personal_thread(waiter.clone());
    let parked = host.board().service().wait(&caller, input).await.unwrap();
    assert!(matches!(parked, BoardWaitResult::Parked { .. }));
}

fn board_wakes(host: &Host, id: &ThreadId) -> Vec<InputAccepted> {
    let lines = host.store().read_after(id, 0).unwrap();
    (lines.into_iter())
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(a) if a.client_request_id.starts_with("board-wake:") => Some(a),
            _ => None,
        })
        .collect()
}

/// A thread parked on a board that is deleted is told so at once; its wait would never end.
#[tokio::test]
async fn a_thread_waiting_on_a_deleted_board_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let host = open(dir.path(), 1, true).await;
    let owner = thread_with_board(&host, "owner").await;
    let waiter = start_thread(&host, "waiter").await;
    host.board()
        .store()
        .add_child(
            &BoardId::for_owner(&owner),
            &waiter,
            BoardTrustPartition::Personal,
        )
        .unwrap();
    park(&host, &owner, &waiter, 600_000).await;
    assert_deletes(&host, dir.path(), &owner).await;
    eventually("the waiter is told", || {
        board_wakes(&host, &waiter).len() == 1
    })
    .await;
    let told = board_wakes(&host, &waiter).remove(0).text;
    assert!(told.contains("was deleted"), "{told}");
    host.shutdown().await;
}

/// A wait whose time ran out while its thread was deleted ends when the thread is restored.
#[tokio::test]
async fn a_restored_board_ends_the_wait_that_ran_out_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let host = open(dir.path(), 1, true).await;
    let owner = thread_with_board(&host, "owner").await;
    park(&host, &owner, &owner, 1_500).await;
    let receipt = host.delete_thread_with_receipt(&owner).await.unwrap();
    assert!(!folder(dir.path(), &owner).exists());
    let board = BoardId::for_owner(&owner);
    assert!(!host.board().active_stall_boards().contains(&board));
    // discipline-allow: test-fixed-sleep the wait's own deadline has to pass while there is no board
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    host.restore_deleted_thread(&receipt.receipt_id)
        .await
        .unwrap();
    assert!(
        host.board().active_stall_boards().contains(&board),
        "the restored board is not watched for stalls"
    );
    eventually("the wait timed out", || {
        (board_wakes(&host, &owner).iter()).any(|wake| wake.text.contains("timed out"))
    })
    .await;
    host.shutdown().await;
}

/// The start opens every board to see what it owes, and keeps only those still in use open.
#[tokio::test]
async fn a_dormant_board_is_not_kept_open_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (dormant, waited_on) = first_generation(dir.path(), |host| {
        Box::pin(async move {
            let dormant = thread_with_board(&host, "dormant").await;
            let waited_on = thread_with_board(&host, "waited-on").await;
            park(&host, &waited_on, &waited_on, 600_000).await;
            (dormant, waited_on)
        })
    });
    for id in [&dormant, &waited_on] {
        let monitor = serde_json::json!({"lastSeenHighWater": 1000, "dormant": true});
        let path = folder(dir.path(), id).join("board/stall-monitor.json");
        std::fs::write(path, monitor.to_string()).unwrap();
    }
    let host = open(dir.path(), 2, true).await;
    let kept = [BoardId::for_owner(&waited_on)];
    // For a while without a break: the start opens the boards one by one before it closes any.
    let steady = std::cell::Cell::new(0);
    eventually("only the board with a wait stays open", || {
        let settled = host.board().store().open_boards() == kept;
        steady.set(if settled { steady.get() + 1 } else { 0 });
        steady.get() == 50
    })
    .await;
    assert_deletes(&host, dir.path(), &dormant).await;
    host.shutdown().await;
}

/// A file of the thread that a client is still downloading (a paused video) does not keep it.
#[tokio::test]
async fn a_thread_whose_file_is_being_streamed_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let host = open(dir.path(), 1, true).await;
    let id = thread_with_board(&host, "streamed").await;
    let blobs = folder(dir.path(), &id).join("blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let clip = blobs.join("clip.mp4");
    std::fs::write(&clip, b"video").unwrap();
    let file = std::fs::File::open(&clip).unwrap();
    let streamed = goat2_host_kit::streamed_file::StreamedFile::new(file, Some(&clip));
    assert_deletes(&host, dir.path(), &id).await;
    if cfg!(windows) {
        assert!(streamed.run(|file| file.metadata()).await.is_err());
    }
    host.shutdown().await;
}
