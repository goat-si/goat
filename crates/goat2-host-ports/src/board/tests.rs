use std::sync::Arc;

use goat2_board::store::{BoardStore, FileBoardStore};
use goat2_board::validate::NoAttachments;
use goat2_board::{BoardEffectiveWakePolicy, BoardError, FixedClock};
use goat2_contracts::{BoardErrorCode, BoardId, BoardTrustPartition, ThreadId};
use serde_json::json;

use super::*;

fn service(root: &std::path::Path) -> StoreBoardService<FileBoardStore> {
    let clock = Arc::new(FixedClock::new(1_765_000_000_000));
    let store = FileBoardStore::open(root.to_path_buf(), clock).unwrap();
    StoreBoardService::new(Arc::new(store), Arc::new(NoAttachments))
}

#[test]
fn tool_paths_are_unique_and_round_trip() {
    let mut seen = std::collections::BTreeSet::new();
    for tool in BoardTool::ALL {
        assert!(seen.insert(tool.path()));
        assert_eq!(BoardTool::from_path(tool.path()), Some(tool));
    }
    assert_eq!(BoardTool::from_path("board.delete"), None);
    assert!(BoardTool::Post.writes() && !BoardTool::Read.writes());
}

#[test]
fn store_errors_keep_their_resync_fields() {
    let error = BoardServiceError::from(BoardError::CursorExpired {
        retained_from_seq: 101,
        high_water: 240,
    });
    assert_eq!(error.code(), BoardErrorCode::CursorExpired);
    assert_eq!(error.body.retained_from_seq, Some(101));
    assert_eq!(error.body.high_water, Some(240));
}

#[tokio::test]
async fn summary_of_a_board_never_created_is_none_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path());
    let board = BoardId::for_owner(&ThreadId::new("thr_never"));
    let summary = service.summary(&BoardCaller::Person, &board).await.unwrap();
    assert_eq!(summary, None);
    assert!(!dir.path().join("thr_never").exists());
}

#[tokio::test]
async fn dispatch_posts_reads_and_maps_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path());
    let owner = ThreadId::new("thr_owner");
    service
        .store()
        .create_board(
            &owner,
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .unwrap();
    let board = BoardId::for_owner(&owner);
    let person = BoardCaller::Person;

    let posted = dispatch_tool(
        &service,
        &person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "instruction", "text": "Start with the store.", "clientRequestId": "p1"}),
    )
    .await
    .unwrap();
    assert_eq!(posted["replayed"], json!(false));
    assert_eq!(posted["event"]["author"], json!({"kind": "person"}));

    let forged = dispatch_tool(
        &service,
        &person,
        BoardTool::Post,
        json!({"boardId": board, "kind": "ask", "text": "x", "clientRequestId": "p2", "author": {"kind": "system"}}),
    )
    .await
    .unwrap_err();
    assert_eq!(forged.code(), BoardErrorCode::InvalidInput);

    let owner_caller = BoardCaller::personal_thread(owner.clone());
    let read = dispatch_tool(
        &service,
        &owner_caller,
        BoardTool::Read,
        json!({"boardId": board}),
    )
    .await
    .unwrap();
    let texts: Vec<_> = read["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["text"].clone())
        .collect();
    assert!(texts.contains(&json!("Start with the store.")));

    let stranger = BoardCaller::personal_thread(ThreadId::new("thr_stranger"));
    let refused = dispatch_tool(
        &service,
        &stranger,
        BoardTool::Read,
        json!({"boardId": board}),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code(), BoardErrorCode::NotMember);

    let conflict = dispatch_tool(
        &service,
        &person,
        BoardTool::PlanUpdate,
        json!({"boardId": board, "expectedRevision": 7, "outcomes": []}),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.code(), BoardErrorCode::PlanConflict);
    assert_eq!(conflict.body.current_revision, Some(0));
}
