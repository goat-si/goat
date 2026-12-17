//! The board hub's listener lifetime and the board refusal mapping.

use std::sync::Arc;

use goat2_contracts::{
    AgentSurfaceErrorCode, BoardErrorCode, BoardId, BoardWsAction, ClientFrame, ThreadId,
};
use goat2_host_ports::board::{
    AttachmentBlobIndex, BoardCaller, BoardEffectiveWakePolicy, BoardServiceError, HostBoardRuntime,
};

use super::{BoardHub, Taken, command_error, take_frame};

struct NoBlobs;

impl AttachmentBlobIndex for NoBlobs {
    fn blob_name(&self, _thread: &ThreadId, _id: &str) -> Option<String> {
        None
    }
    fn keep(&self, _thread: &ThreadId, _ids: &[String], _key: &str) -> Option<(Vec<String>, u64)> {
        None
    }
    fn unkeep(&self, _thread: &ThreadId, _ids: &[String], _key: &str, _at: u64) {}
}

fn runtime(dir: &std::path::Path) -> Arc<HostBoardRuntime> {
    Arc::new(HostBoardRuntime::open(dir.join("threads"), Arc::new(NoBlobs)).unwrap())
}

#[tokio::test]
async fn the_hub_listens_while_it_lives_and_nudges_only_watched_boards() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let hub = BoardHub::new(runtime.clone());
    assert_eq!(runtime.effects().listener_count(), 1);
    // A live view wakes nobody: it never lets a board.wait park.
    assert!(!runtime.effects().has_wake_listener());
    let owner = ThreadId::new("thr_owner");
    let board = BoardId::for_owner(&owner);
    let mut watched = hub.watch(&board);
    let mut other = hub.watch(&BoardId::for_owner(&ThreadId::new("thr_other")));
    assert_eq!(hub.watched_count(), 2);
    runtime
        .create_board(
            owner,
            goat2_contracts::BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    let post: goat2_contracts::BoardPostInput = serde_json::from_value(serde_json::json!({
        "boardId": board, "kind": "progress", "text": "hi", "clientRequestId": "c1"
    }))
    .unwrap();
    goat2_host_ports::board::BoardService::post(
        runtime.service().as_ref(),
        &BoardCaller::Person,
        post,
    )
    .await
    .unwrap();
    assert!(watched.has_changed().unwrap(), "the post nudged its board");
    assert!(
        !other.has_changed().unwrap(),
        "another board was not nudged"
    );
    watched.mark_unchanged();
    other.mark_unchanged();
    drop(hub);
    assert_eq!(
        runtime.effects().listener_count(),
        0,
        "dropping the hub unregisters it"
    );
}

#[test]
fn a_lost_cursor_maps_to_expired_with_the_board_body_as_details() {
    let mut error = BoardServiceError::new(BoardErrorCode::CursorExpired, "too old");
    error.body.retained_from_seq = Some(40);
    let mapped = command_error(&error);
    assert_eq!(mapped.code, AgentSurfaceErrorCode::Expired);
    assert_eq!(mapped.reason, "cursor_expired");
    assert!(!mapped.retryable);
    let details = mapped.details.unwrap();
    assert_eq!(details["code"], "cursor_expired");
    assert_eq!(details["retainedFromSeq"], 40);
    let busy = command_error(&BoardServiceError::new(BoardErrorCode::Busy, "busy"));
    assert_eq!(busy.code, AgentSurfaceErrorCode::Unavailable);
    assert!(busy.retryable);
}

#[test]
fn only_board_frames_are_taken() {
    let frame = ClientFrame::BoardAction {
        req_id: "r".into(),
        client_request_id: "c".into(),
        action: BoardWsAction::ListForThread {
            thread_id: ThreadId::new("thr_a"),
        },
    };
    assert!(matches!(take_frame(frame), Ok(Taken::Action { .. })));
    let sub = serde_json::from_value(
        serde_json::json!({"type":"subscribe_board","reqId":"s","boardId":"brd_a","v2":true}),
    )
    .unwrap();
    assert!(matches!(
        take_frame(sub),
        Ok(Taken::Subscribe { v2: true, .. })
    ));
    let other = ClientFrame::Pong { at: "now".into() };
    assert!(take_frame(other).is_err());
}
