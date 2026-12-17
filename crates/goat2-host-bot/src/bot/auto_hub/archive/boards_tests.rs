use super::super::canonical;
use super::*;
use crate::bot::HostBots as _;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use goat2_contracts::{
    BoardEpoch, BoardEventKind, BoardMembersInput, BoardPostInput, BoardReadInput,
    BoardTrustPartition, BoardWaitInput, BoardWaitResult, BoardWaiterView, BotId,
};
use goat2_host_peer::rpc::{BoardPushWake, BoardWakeCause};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardService as _, BoardStore as _,
};
use std::sync::Arc;

pub(crate) const CHILD: &str = "thr_remote_child";
const CANARY: &str = "board-archive-fixture-secret";

pub(crate) async fn desk() -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut options = HostOptions::new(
        dir.path().to_owned(),
        0,
        "fixture".into(),
        "/local-only".into(),
    );
    options.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.bot_services().pool_switch.set(false).unwrap();
    host.start(&[]).await.unwrap();
    (dir, host)
}

fn roster() -> BTreeMap<String, String> {
    BTreeMap::from([("A/goat".to_owned(), "goat".to_owned())])
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

/// The main bot's board with a member on another machine parked on it, a post that wakes it, the
/// remote wake still queued, and one receipt of a wake the main bot's own thread received.
pub(crate) async fn busy_board(host: &Host) -> (ThreadId, BoardEpoch, BoardWaiterView) {
    let owner = host.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let personal = BoardTrustPartition::Personal;
    let summary = host
        .board()
        .create_board(owner.clone(), personal, BoardEffectiveWakePolicy::Always)
        .await
        .unwrap();
    let (board, child) = (summary.board_id.clone(), ThreadId::new(CHILD));
    let (b, c) = (board.clone(), child.clone());
    host.board()
        .with_store(move |s| s.add_child(&b, &c, personal))
        .await
        .unwrap();
    let service = host.board().service();
    let high = service
        .summary(&BoardCaller::Person, &board)
        .await
        .unwrap()
        .unwrap()
        .high_water;
    let kid = BoardCaller::thread(child.clone(), personal);
    let wait = BoardWaitInput {
        board_id: board.clone(),
        epoch: summary.epoch.clone(),
        after_seq: high,
        filter: Default::default(),
        timeout_ms: Some(30 * 60 * 1000),
        until_answer_to: None,
    };
    let BoardWaitResult::Parked { waiter } = service.wait(&kid, wait).await.unwrap() else {
        panic!("the member parks");
    };
    let me = BoardCaller::thread(owner.clone(), personal);
    service
        .channel(
            &me,
            goat2_contracts::BoardChannelInput {
                board_id: board.clone(),
                op: goat2_contracts::BoardChannelOp::Create,
                channel: Some("ops".into()),
                topic: Some(format!("secret {CANARY}")),
                member_id: None,
                include_archived: false,
            },
        )
        .await
        .unwrap();
    let post = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board.clone(),
        kind: BoardEventKind::Instruction,
        text: format!("deploy with {CANARY}"),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id: "post-1".into(),
    };
    let posted = service.post(&me, post).await.unwrap().event;
    let dir = &host.options().data_dir;
    let cause = BoardWakeCause::Waiter {
        waiter_id: waiter.waiter_id.clone(),
        after_seq: waiter.after_seq,
    };
    let wake = BoardPushWake::new(board.clone(), child, cause, waiter.expires_at_ms, None);
    assert!(
        BoardWakeOutbox::at(dir)
            .enqueue("peer-x", wake, now())
            .unwrap()
    );
    let mention = BoardWakeCause::Delivery {
        event_id: posted.event_id,
        member_id: goat2_contracts::BoardMemberId::new("bmb_elsewhere"),
        urgent: false,
    };
    let received = BoardPushWake::new(board, owner.clone(), mention, now() + 60_000, None);
    BoardWakeReceipts::at(dir).record(&received, now()).unwrap();
    (owner, summary.epoch, waiter)
}

async fn events(
    host: &Host,
    owner: &ThreadId,
    epoch: &BoardEpoch,
) -> Vec<goat2_contracts::BoardEvent> {
    let input = BoardReadInput {
        tail: None,
        seqs: Vec::new(),
        channel: None,
        compact: false,
        board_id: BoardId::for_owner(owner),
        after_seq: Some(0),
        epoch: Some(epoch.clone()),
        limit: None,
        query: None,
    };
    host.board()
        .service()
        .read(&BoardCaller::Person, input)
        .await
        .unwrap()
        .events
}

async fn member(host: &Host, owner: &ThreadId) -> goat2_contracts::BoardMembership {
    let input = BoardMembersInput {
        board_id: BoardId::for_owner(owner),
        include_inactive: true,
    };
    let members = host.board().service().members(&BoardCaller::Person, input);
    members
        .await
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.thread_key.as_str() == CHILD)
        .unwrap()
}

#[tokio::test]
async fn boards_move_whole_redacted_and_renamed_before_activation() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let _guard = a.approval_values().register(CANARY).unwrap();
    let (owner, epoch, waiter) = busy_board(&a).await;
    // A message that happens to be a thread id is text, not an identity: it moves as written.
    let id_text = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: BoardId::for_owner(&owner),
        kind: BoardEventKind::Progress,
        text: owner.as_str().to_owned(),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id: "id-text".into(),
    };
    let me = BoardCaller::thread(owner.clone(), BoardTrustPartition::Personal);
    a.board().service().post(&me, id_text).await.unwrap();
    // A complete final record without its newline is committed (the journal's recovery reads
    // it), so the move keeps it.
    let journal = a
        .board()
        .threads_root()
        .join(owner.as_str())
        .join("board")
        .join("board.jsonl");
    let mut raw = std::fs::read(&journal).unwrap();
    assert_eq!(raw.pop(), Some(b'\n'));
    std::fs::write(&journal, &raw).unwrap();
    let before = events(&a, &owner, &epoch).await;
    let kept = member(&a, &owner).await;

    let bytes = export(&a, &roster()).await.unwrap();
    let wire = std::str::from_utf8(&bytes).unwrap();
    assert!(wire.contains("\"boards\"") && !wire.contains(CANARY));
    let map = stage(&b, "move", &bytes).await.unwrap();
    // Staged is inert: no board is written before the move activates.
    let journals = |host: &Host| {
        std::fs::read_dir(host.board().threads_root())
            .map(|dir| {
                dir.flatten()
                    .filter(|e| e.path().join("board").join("board.jsonl").exists())
                    .count()
            })
            .unwrap_or(0)
    };
    assert_eq!(journals(&b), 0);
    activate(&b, "move").await.unwrap();
    activate(&b, "move").await.unwrap();
    assert_eq!(journals(&b), 1);
    let moved = b
        .bot(&BotId::new(&map["A/goat"]))
        .unwrap()
        .session_thread_id;
    assert_ne!(moved, owner);
    let board = BoardId::for_owner(&moved);

    let after = events(&b, &moved, &epoch).await;
    assert_eq!(after.len(), before.len());
    for (x, y) in before.iter().zip(&after) {
        assert_eq!((x.seq, &x.event_id, &x.kind), (y.seq, &y.event_id, &y.kind));
        assert_eq!(y.board_id, board);
    }
    let deploy = after
        .iter()
        .find(|e| e.text.starts_with("deploy with "))
        .unwrap();
    assert!(!deploy.text.contains(CANARY));
    assert_eq!(after.last().unwrap().text, owner.as_str());
    let moved_member = member(&b, &moved).await;
    assert_eq!(moved_member, kept);
    let key = board.clone();
    let pending = b
        .board()
        .with_store(move |s| s.pending_wakes(&key))
        .await
        .unwrap();
    assert!(
        pending
            .iter()
            .any(|(w, t)| w.waiter_id == waiter.waiter_id && t.as_str() == CHILD)
    );
    let dir = &b.options().data_dir;
    let queued = BoardWakeOutbox::at(dir).pending().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].wake.board_id, board);
    assert_eq!(
        queued[0].wake.wake_id,
        format!("w:{CHILD}:{}", waiter.waiter_id.as_str())
    );
    let receipts = BoardWakeReceipts::at(dir)
        .export(&BTreeSet::from([moved.clone()]))
        .unwrap();
    assert_eq!(receipts.len(), 1);
    assert!(receipts[0].0.starts_with(&format!("d:{}:", moved.as_str())));
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn legacy_manifest_stages_and_a_tampered_board_is_refused() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let legacy = export(&a, &roster()).await.unwrap();
    assert!(!std::str::from_utf8(&legacy).unwrap().contains("\"boards\""));
    stage(&b, "legacy", &legacy).await.unwrap();
    activate(&b, "legacy").await.unwrap();

    busy_board(&a).await;
    let bytes = export(&a, &roster()).await.unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let boards = value["boards"]["boards"].as_object_mut().unwrap();
    let (_, board) = boards.iter_mut().next().unwrap();
    board["sha256"] = serde_json::Value::String("0".repeat(64));
    let tampered = canonical(&value).unwrap();
    assert!(stage(&b, "tampered", &tampered).await.is_err());
    a.shutdown().await;
    b.shutdown().await;
}
