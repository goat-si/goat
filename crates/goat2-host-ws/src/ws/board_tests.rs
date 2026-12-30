//! The board hub's listener lifetime and the board refusal mapping.

use std::sync::Arc;

use goat2_contracts::{
    AgentSurfaceErrorCode, BoardErrorCode, BoardId, BoardWsAction, ClientFrame, ThreadId,
};
use goat2_host_ports::board::{
    AttachmentBlobIndex, BoardCaller, BoardEffectiveWakePolicy, BoardServiceError, HostBoardRuntime,
};

use super::actions::list_bot_rooms;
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

fn bot(id: &str, session: &str, extra: serde_json::Value) -> goat2_contracts::BotProfile {
    let mut raw = serde_json::json!({
        "botId": id, "name": id, "purpose": "", "role": "member", "sessionThreadId": session,
        "face": {"color": "#336699", "goat": false, "shape": "circle"},
        "defaultModelSelection": {"instanceId": "codex", "model": "m"},
    });
    raw.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(raw).unwrap()
}

#[tokio::test]
async fn bot_rooms_are_the_boards_two_or_more_live_bots_share() {
    use goat2_contracts::BoardTrustPartition::Personal;
    use goat2_host_ports::board::BoardService;
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let board = async |owner: &str, members: &[&str]| {
        let owner = ThreadId::new(owner);
        let id = BoardId::for_owner(&owner);
        runtime
            .create_board(owner, Personal, BoardEffectiveWakePolicy::Always)
            .await
            .unwrap();
        for member in members {
            let input = goat2_contracts::BoardJoinInput {
                alias: None,
                channels: Vec::new(),
                board_id: id.clone(),
            };
            runtime
                .service()
                .join(
                    &BoardCaller::thread(ThreadId::new(*member), Personal),
                    input,
                )
                .await
                .unwrap();
        }
        id
    };
    let none = serde_json::json!({});
    let bots = [
        bot("a", "thr_a", none.clone()),
        bot(
            "b",
            "thr_b",
            serde_json::json!({"chatTabs": [{"threadId": "thr_b2"}]}),
        ),
        bot("c", "thr_c", none.clone()),
        bot(
            "gone",
            "thr_gone",
            serde_json::json!({"archivedAt": "2026-12-01T00:00:00Z"}),
        ),
    ];
    // A coding thread owns this one. The second bot is there with another of its chats.
    let shared = board("thr_work", &["thr_c", "thr_worker", "thr_b2"]).await;
    // The bot whose chat it is comes first.
    let own = board("thr_b", &["thr_a"]).await;
    // One bot twice, one bot with a plain thread, and one with an archived bot are not rooms.
    board("thr_solo", &["thr_b", "thr_b2"]).await;
    board("thr_plain", &["thr_a", "thr_worker"]).await;
    board("thr_old", &["thr_a", "thr_gone"]).await;

    let found = list_bot_rooms(&runtime, &bots).await.unwrap();
    assert!(!found.truncated);
    let ids = |board: &BoardId| -> Vec<&str> {
        found
            .rooms
            .iter()
            .find(|room| &room.board_id == board)
            .map(|room| room.bot_ids.iter().map(|id| id.as_str()).collect())
            .unwrap_or_default()
    };
    assert_eq!(found.rooms.len(), 2);
    assert_eq!(ids(&shared), ["c", "b"]);
    assert_eq!(ids(&own), ["b", "a"]);
    assert!(
        found
            .rooms
            .windows(2)
            .all(|pair| pair[0].last_event_at >= pair[1].last_event_at)
    );

    // A home with one bot is never asked to read its boards.
    let alone = list_bot_rooms(&runtime, &bots[..1]).await.unwrap();
    assert!(alone.rooms.is_empty());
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
        machine: None,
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

struct FailingPlanRead {
    inner: Arc<dyn goat2_host_ports::board::BoardService>,
    updates: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl goat2_host_ports::board::BoardService for FailingPlanRead {
    async fn summary(
        &self,
        caller: &BoardCaller,
        board_id: &BoardId,
    ) -> goat2_host_ports::board::BoardServiceResult<Option<goat2_contracts::BoardSummary>> {
        self.inner.summary(caller, board_id).await
    }
    async fn read(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardReadInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardReadResult> {
        self.inner.read(caller, input).await
    }
    async fn post(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardPostInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardPostResult> {
        self.inner.post(caller, input).await
    }
    async fn wait(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardWaitInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardWaitResult> {
        self.inner.wait(caller, input).await
    }
    async fn ack(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardAckInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardAckResult> {
        self.inner.ack(caller, input).await
    }
    async fn channel(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardChannelInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardChannelResult> {
        self.inner.channel(caller, input).await
    }
    async fn members(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardMembersInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardMembersResult> {
        self.inner.members(caller, input).await
    }
    async fn join(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardJoinInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardJoinResult> {
        self.inner.join(caller, input).await
    }
    async fn leave(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardLeaveInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardLeaveResult> {
        self.inner.leave(caller, input).await
    }
    async fn plan_read(
        &self,
        _caller: &BoardCaller,
        _input: goat2_contracts::BoardPlanReadInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardPlanReadResult> {
        Err(BoardServiceError::new(
            BoardErrorCode::Busy,
            "transient read failure",
        ))
    }
    async fn plan_update(
        &self,
        caller: &BoardCaller,
        input: goat2_contracts::BoardPlanUpdateInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardPlanUpdateResult> {
        self.updates
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.plan_update(caller, input).await
    }
    async fn tombstone(
        &self,
        caller: &BoardCaller,
        board_id: &BoardId,
    ) -> goat2_host_ports::board::BoardServiceResult<()> {
        self.inner.tombstone(caller, board_id).await
    }
}

#[tokio::test]
async fn legacy_plan_update_propagates_plan_read_error_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime(dir.path());
    let service = FailingPlanRead {
        inner: rt.service_dyn(),
        updates: std::sync::atomic::AtomicUsize::new(0),
    };
    let input = goat2_contracts::BoardPlanUpdateInput {
        board_id: BoardId::for_owner(&ThreadId::new("thr_owner")),
        expected_revision: 1,
        goal: None,
        outcomes: vec![goat2_contracts::BoardOutcome {
            id: "o1".into(),
            text: "stripped".into(),
            channel: None,
            members: Vec::new(),
        }],
    };
    let err = super::actions::plan_update_compat(&service, &BoardCaller::Person, input, false)
        .await
        .unwrap_err();
    assert_eq!(err.code(), BoardErrorCode::Busy);
    assert_eq!(
        service.updates.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "failed legacy plan_read must not proceed to plan_update"
    );
}

#[tokio::test]
async fn ticker_stops_when_last_board_watch_drops_and_restarts_on_next_watch() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime(dir.path());
    let hub = BoardHub::new(rt);
    assert!(
        !hub.ticker_running(),
        "idle hub must not spawn a board ticker before any board is watched"
    );
    let board = BoardId::for_owner(&ThreadId::new("thr_ticker_idle"));
    let watched = hub.watch(&board);
    assert!(hub.ticker_running(), "watching a board starts the ticker");
    drop(watched);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while hub.ticker_running() && tokio::time::Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep bounded poll waiting for 1s board ticker idle exit
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        !hub.ticker_running(),
        "ticker must exit cleanly when no boards are watched"
    );
    assert_eq!(hub.watched_count(), 0);

    let watched_again = hub.watch(&board);
    assert!(
        hub.ticker_running(),
        "next watch must re-arm the ticker after idle exit"
    );
    drop(watched_again);
}
