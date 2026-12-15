//! [HostBoardRuntime], [BoardEffectHub] and [ThreadBlobAttachments].

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BoardAttachmentId, BoardErrorCode, BoardId,
    BoardTrustPartition, ThreadId,
};
use serde_json::json;

use super::*;

const NOW_MS: u64 = 1_765_000_000_000;

/// Records each committed change, and whether the board journal already held it when the listener
/// ran (the hand-off happens after commit).
#[derive(Default)]
struct Recorder {
    posts: Mutex<Vec<(BoardId, String, bool)>>,
    tombstones: Mutex<Vec<BoardId>>,
    journal: Mutex<Option<std::path::PathBuf>>,
}

impl BoardEffects for Recorder {
    fn post_committed(&self, board_id: &BoardId, outcome: &PostOutcome) {
        let committed = self
            .journal
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .is_some_and(|journal| journal.contains(&outcome.result.event.text));
        self.posts.lock().unwrap().push((
            board_id.clone(),
            outcome.result.event.text.clone(),
            committed,
        ));
    }

    fn tombstoned(&self, board_id: &BoardId, _outcome: &TombstoneOutcome) {
        self.tombstones.lock().unwrap().push(board_id.clone());
    }
}

struct Panics;

impl BoardEffects for Panics {
    fn post_committed(&self, _: &BoardId, _: &PostOutcome) {
        panic!("listener failure");
    }

    fn tombstoned(&self, _: &BoardId, _: &TombstoneOutcome) {
        panic!("listener failure");
    }
}

#[derive(Default)]
struct Counts(AtomicUsize);

impl BoardEffects for Counts {
    fn post_committed(&self, _: &BoardId, _: &PostOutcome) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn tombstoned(&self, _: &BoardId, _: &TombstoneOutcome) {}
}

fn runtime(root: &Path) -> HostBoardRuntime {
    HostBoardRuntime::open_with_clock(root.to_path_buf(), Arc::new(FixedClock::new(NOW_MS)))
        .unwrap()
}

fn entries(root: &Path) -> usize {
    std::fs::read_dir(root).map_or(0, |dir| dir.count())
}

async fn owner_board(runtime: &HostBoardRuntime, owner: &str) -> BoardId {
    let owner = ThreadId::new(owner);
    runtime
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    BoardId::for_owner(&owner)
}

async fn post(
    runtime: &HostBoardRuntime,
    board: &BoardId,
    text: &str,
    attachments: &[&str],
) -> BoardServiceResult<serde_json::Value> {
    dispatch_tool(
        runtime.service().as_ref(),
        &BoardCaller::Person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": text, "clientRequestId": text, "attachmentIds": attachments}),
    )
    .await
}

#[tokio::test]
async fn opening_creates_nothing_and_boards_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("threads");
    std::fs::create_dir_all(root.join("thr_existing")).unwrap();
    let board = {
        let runtime = runtime(&root);
        let never = BoardId::for_owner(&ThreadId::new("thr_existing"));
        let summary = runtime
            .service_dyn()
            .summary(&BoardCaller::Person, &never)
            .await
            .unwrap();
        assert_eq!(summary, None);
        assert_eq!(
            entries(&root.join("thr_existing")),
            0,
            "no board folder before a board exists"
        );
        assert_eq!(runtime.threads_root(), root.as_path());

        let board = owner_board(&runtime, "thr_owner").await;
        post(&runtime, &board, "Keep this across a restart.", &[])
            .await
            .unwrap();
        runtime.flush().unwrap();
        board
    };
    let reopened = runtime(&root);
    let read = dispatch_tool(
        reopened.service().as_ref(),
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
            .any(|event| event["text"] == json!("Keep this across a restart."))
    );
    let summary = reopened
        .with_store({
            let board = board.clone();
            move |store| store.summary(&board)
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.high_water, read["highWater"].as_u64().unwrap());
}

#[tokio::test]
async fn registered_listeners_see_posts_and_tombstones_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let recorder = Arc::new(Recorder::default());
    let counts = Arc::new(Counts::default());
    // Registered before any board exists, with a panicking listener between the two: the others
    // still see every change.
    runtime.effects().register(recorder.clone());
    let panics = runtime.effects().register(Arc::new(Panics));
    let counted = runtime.effects().register(counts.clone());
    assert_eq!(runtime.effects().listener_count(), 3);

    let board = owner_board(&runtime, "thr_owner").await;
    *recorder.journal.lock().unwrap() = Some(dir.path().join("thr_owner/board/board.jsonl"));
    post(&runtime, &board, "First step.", &[]).await.unwrap();
    // A replay is not a new commit.
    post(&runtime, &board, "First step.", &[]).await.unwrap();
    assert_eq!(
        *recorder.posts.lock().unwrap(),
        vec![(board.clone(), "First step.".to_owned(), true)]
    );
    assert_eq!(counts.0.load(Ordering::SeqCst), 1);

    assert!(runtime.effects().unregister(counted));
    assert!(!runtime.effects().unregister(counted));
    assert!(runtime.effects().unregister(panics));
    post(&runtime, &board, "Second step.", &[]).await.unwrap();
    assert_eq!(
        counts.0.load(Ordering::SeqCst),
        1,
        "an unregistered listener hears nothing"
    );
    assert_eq!(recorder.posts.lock().unwrap().len(), 2);

    runtime
        .service()
        .tombstone(&BoardCaller::Person, &board)
        .await
        .unwrap();
    assert_eq!(*recorder.tombstones.lock().unwrap(), vec![board]);
}

fn write_blob(root: &Path, owner: &str, name: &str, bytes: &[u8]) {
    let blobs = root.join(owner).join(THREAD_BLOBS_DIR);
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(blobs.join(name), bytes).unwrap();
}

fn admitted(root: &Path, owner: &str, handle: &str) -> Option<AdmittedAttachment> {
    ThreadBlobAttachments::new(root.to_path_buf())
        .for_board(&BoardId::for_owner(&ThreadId::new(owner)))
        .admitted(&BoardAttachmentId::new(handle))
}

#[test]
fn thread_blobs_admit_only_the_owner_threads_plain_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_blob(root, "thr_owner", "att_notes", b"plain build notes");
    write_blob(root, "thr_other", "att_theirs", b"another thread's file");
    std::fs::create_dir_all(root.join("thr_owner/blobs/att_folder")).unwrap();
    std::fs::write(root.join("thr_owner/outside"), b"outside blobs").unwrap();

    let ok = admitted(root, "thr_owner", "att_notes").unwrap();
    assert_eq!(ok.size_bytes, 17);
    assert!(ok.regular_file && !ok.secret_like);

    for handle in [
        "att_missing",
        "att_folder",
        "att_theirs",
        "att_../outside",
        "att_",
        "notes",
        "att_a/b",
    ] {
        assert!(
            admitted(root, "thr_owner", handle).is_none(),
            "{handle} must be refused"
        );
    }
    // An owner id that is not one plain folder name admits nothing.
    assert!(
        ThreadBlobAttachments::new(root.to_path_buf())
            .for_board(&BoardId::new("brd_.."))
            .admitted(&BoardAttachmentId::new("att_notes"))
            .is_none()
    );
}

#[test]
fn thread_blobs_refuse_oversized_and_secret_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let size = usize::try_from(BOARD_ATTACHMENTS_MAX_TOTAL_BYTES).unwrap() + 1;
    write_blob(root, "thr_owner", "att_big", &vec![b'a'; size]);
    let token = format!("token = ghp_{}", "A1b2C3d4E5".repeat(4));
    assert_ne!(
        goat2_secret_redaction::redact_text(&token),
        token,
        "the fixture must look like a secret"
    );
    write_blob(root, "thr_owner", "att_secret", token.as_bytes());

    let big = admitted(root, "thr_owner", "att_big").unwrap();
    assert_eq!(big.size_bytes, BOARD_ATTACHMENTS_MAX_TOTAL_BYTES + 1);
    assert!(big.secret_like, "an unscanned file is never cleared");
    assert!(
        admitted(root, "thr_owner", "att_secret")
            .unwrap()
            .secret_like
    );
}

#[cfg(unix)]
#[test]
fn thread_blobs_refuse_symlinks() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_blob(root, "thr_owner", "att_real", b"real");
    std::fs::write(root.join("elsewhere"), b"outside the thread").unwrap();
    symlink(
        root.join("elsewhere"),
        root.join("thr_owner/blobs/att_link"),
    )
    .unwrap();
    assert!(admitted(root, "thr_owner", "att_link").is_none());
    assert!(admitted(root, "thr_owner", "att_real").is_some());

    // A blobs folder that is itself a symlink admits nothing, even a real file behind it.
    write_blob(root, "thr_target", "att_real", b"real");
    std::fs::create_dir_all(root.join("thr_linked")).unwrap();
    symlink(root.join("thr_target/blobs"), root.join("thr_linked/blobs")).unwrap();
    assert!(admitted(root, "thr_linked", "att_real").is_none());
}

#[tokio::test]
async fn posts_carry_admitted_attachments_and_refuse_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let board = owner_board(&runtime, "thr_owner").await;
    write_blob(dir.path(), "thr_owner", "att_log", b"build log");
    write_blob(dir.path(), "thr_other", "att_log2", b"not yours");

    let posted = post(&runtime, &board, "See the log.", &["att_log"])
        .await
        .unwrap();
    assert_eq!(posted["event"]["attachmentIds"], json!(["att_log"]));
    for (text, handle) in [("Unknown.", "att_nope"), ("Other thread.", "att_log2")] {
        let refused = post(&runtime, &board, text, &[handle]).await.unwrap_err();
        assert_eq!(refused.code(), BoardErrorCode::AttachmentRejected);
    }
}
