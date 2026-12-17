use super::*;

use crate::api::ReportDeliveryMode;
use crate::bot::auto_hub::archive::boards::tests::{CHILD, busy_board, desk};
use goat2_host_core::mcp::remote_dispatch::{DispatchedThread, RemoteWorkKind};

#[tokio::test]
async fn hub_bot_wakes_wait_while_bot_writes_are_frozen() {
    let (_dir, host) = desk().await;
    let (owner, _, _) = busy_board(&host).await;
    dispatched(&host, &owner);
    let outbox = BoardWakeOutbox::at(&host.options().data_dir);
    super::super::barrier::freeze(&host).await.unwrap();
    assert!(host.bot_runtime().bot_writes_frozen(&host));
    pass(&host).await.unwrap();
    let held = outbox.pending().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(
        held[0].attempts, 0,
        "a frozen Hub never sends its bots' wakes"
    );
    super::super::barrier::thaw(&host);
    pass(&host).await.unwrap();
    // No dialer here: the thawed send fails and backs off, so the wake stays for the next pass.
    let tried = outbox.pending().unwrap();
    assert_eq!(tried.len(), 1);
    assert!(tried[0].attempts >= 1);
    assert!(outbox.dead().unwrap().is_empty());
    host.shutdown().await;
}

/// `owner` launched [CHILD] on peer-x.
fn dispatched(host: &Host, owner: &ThreadId) {
    let svc = host.remote_dispatch();
    let mut state = svc.state.lock().unwrap();
    state.persisted.dispatched.insert(
        "corr".into(),
        DispatchedThread {
            correlation_id: "corr".into(),
            origin_thread_id: owner.clone(),
            remote_peer_node_id: "peer-x".into(),
            remote_peer_name: "peer-x".into(),
            remote_thread_id: Some(ThreadId::new(CHILD)),
            remote_device_id: None,
            work_kind: RemoteWorkKind::Launch,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::Wake,
            created_at: "2026-12-15T00:00:00Z".into(),
        },
    );
}

/// Hotfix 2026-12-16: one post that both mentions a remote member and satisfies its parked
/// board.wait is offered as one push wake (the mention). If that push wake is dead-lettered, the
/// waiter is offered on its own, so it is never closed or stranded unwoken.
#[tokio::test]
async fn one_post_that_mentions_a_waiting_remote_member_is_one_push_wake() {
    use goat2_contracts::{
        BoardEventKind, BoardPostInput, BoardTrustPartition, BoardWaitInput, BoardWaitResult, BotId,
    };
    use goat2_host_ports::board::{BoardCaller, BoardEffectiveWakePolicy, BoardService as _};
    let (_dir, host) = desk().await;
    let owner = host.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let personal = BoardTrustPartition::Personal;
    let summary = (host.board())
        .create_board(owner.clone(), personal, BoardEffectiveWakePolicy::Always)
        .await
        .unwrap();
    let (board, child) = (summary.board_id.clone(), ThreadId::new(CHILD));
    let (b, c) = (board.clone(), child.clone());
    let member = (host.board())
        .with_store(move |s| s.add_child(&b, &c, personal))
        .await
        .unwrap()
        .member_id;
    let service = host.board().service();
    let high = (service.summary(&BoardCaller::Person, &board).await)
        .unwrap()
        .unwrap()
        .high_water;
    let wait = BoardWaitInput {
        board_id: board.clone(),
        epoch: summary.epoch.clone(),
        after_seq: high,
        filter: Default::default(),
        timeout_ms: Some(30 * 60 * 1000),
        until_answer_to: None,
    };
    let kid = BoardCaller::thread(child.clone(), personal);
    let parked = service.wait(&kid, wait).await.unwrap();
    let BoardWaitResult::Parked { waiter } = parked else {
        panic!("the member parks");
    };
    dispatched(&host, &owner);
    let mention = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board.clone(),
        kind: BoardEventKind::Instruction,
        text: "ship it".into(),
        to: vec![member],
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id: "mention-1".into(),
    };
    let me = BoardCaller::thread(owner.clone(), personal);
    service.post(&me, mention).await.unwrap();
    pass(&host).await.unwrap();
    let outbox = BoardWakeOutbox::at(&host.options().data_dir);
    let pending = outbox.pending().unwrap();
    assert_eq!(
        pending.len(),
        1,
        "one push wake for the member: {pending:?}"
    );
    assert!(matches!(
        pending[0].wake.cause,
        BoardWakeCause::Delivery { .. }
    ));
    // The mention is dead-lettered (refused): the waiter it carried is offered on its own.
    let id = pending[0].wake.wake_id.clone();
    outbox
        .dead_letter(&id, DeadReason::Refused, now_ms())
        .unwrap();
    pass(&host).await.unwrap();
    let pending = outbox.pending().unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert!(matches!(
        &pending[0].wake.cause,
        BoardWakeCause::Waiter { waiter_id, .. } if *waiter_id == waiter.waiter_id
    ));
    host.shutdown().await;
}
