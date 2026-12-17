//! The person clears a "Needs you" item: `board.ack {state: resolved}` from the person is recorded as the
//! owner membership's resolved receipt, survives a restart and a compaction snapshot, and comes back on the
//! person's reads (`resolvedReceipts`) so a reloaded client never shows the item again.
mod common;

use common::*;
use goat2_board::{
    AuthenticatedPrincipal as Caller, BoardError,
    store::{BoardStore, snapshot},
};
use goat2_contracts::*;

fn owner_member(f: &Fixture) -> BoardMemberId {
    f.store
        .members(
            &Caller::Person,
            &BoardMembersInput {
                board_id: f.board.clone(),
                include_inactive: true,
            },
        )
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.origin == BoardMembershipOrigin::Owner)
        .expect("owner membership")
        .member_id
}

fn resolve(f: &Fixture, event_id: &BoardEventId) -> Result<BoardAckResult, BoardError> {
    f.store.ack(
        &Caller::Person,
        &BoardAckInput {
            board_id: f.board.clone(),
            event_id: event_id.clone(),
            state: BoardDeliveryState::Resolved,
        },
    )
}

fn resolved_ids(read: &BoardReadResult) -> Vec<BoardEventId> {
    read.resolved_receipts
        .iter()
        .map(|r| {
            assert_eq!(r.state, BoardDeliveryState::Resolved);
            r.event_id.clone()
        })
        .collect()
}

#[test]
fn person_resolves_a_departed_members_blocked_item_and_it_survives_restart_and_snapshot() {
    let mut f = fixture();
    let (worker, _) = f.child("thr_worker");
    f.post(&worker, "warming up", "p0").unwrap();
    let blocked = f
        .post_input(
            &worker,
            f.input(BoardEventKind::Blocked, "need the staging key", "b1"),
        )
        .unwrap()
        .result
        .event;
    f.post_input(&worker, f.input(BoardEventKind::Done, "shipped", "d1"))
        .unwrap();
    f.store
        .leave(
            &worker,
            &BoardLeaveInput {
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    f.store.flush().unwrap();
    let board_dir = f.dir.path().join("thr_owner/board");
    let before: serde_json::Value = snapshot::read(&board_dir.join("state.json")).unwrap();

    let receipt = resolve(&f, &blocked.event_id).unwrap().receipt;
    assert_eq!(receipt.member_id, owner_member(&f));
    assert_eq!(receipt.state, BoardDeliveryState::Resolved);
    assert_eq!(
        resolved_ids(&f.read_all(&Caller::Person)),
        std::slice::from_ref(&blocked.event_id)
    );
    // Its own record kind: a store that predates it refuses the record instead of replaying it as a
    // member's delivery receipt.
    let journal = std::fs::read_to_string(board_dir.join("board.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(last["kind"], "person_resolved", "{last}");
    assert!(
        !journal.contains("\"kind\":\"receipt\""),
        "no delivery receipt was written"
    );

    // Journal tail replay: the snapshot from before the resolve, then the journal.
    f.reopen();
    snapshot::write(&board_dir.join("state.json"), &before).unwrap();
    assert_eq!(
        resolved_ids(&f.read_all(&Caller::Person)),
        std::slice::from_ref(&blocked.event_id)
    );
    // Snapshot replay: compaction drops the oldest events and rewrites the journal with events only,
    // so after a reopen the resolution comes from the snapshot.
    f.store.compact(&f.board, 3).unwrap();
    assert_eq!(
        f.store
            .summary(&f.board)
            .unwrap()
            .unwrap()
            .retained_from_seq,
        blocked.seq
    );
    f.reopen();
    assert_eq!(
        resolved_ids(&f.read_all(&Caller::Person)),
        std::slice::from_ref(&blocked.event_id)
    );

    // Idempotent: the second resolve changes nothing.
    let again = resolve(&f, &blocked.event_id).unwrap().receipt;
    assert_eq!(again, receipt);
}

#[test]
fn person_resolve_refuses_read_state_routine_events_and_the_persons_own_posts() {
    let f = fixture();
    let (worker, _) = f.child("thr_worker");
    let ask = f
        .post_input(&worker, f.input(BoardEventKind::Ask, "which branch?", "a1"))
        .unwrap()
        .result
        .event;
    let progress = f.post(&worker, "50% done", "p1").unwrap().result.event;
    let own = f
        .post_input(
            &Caller::Person,
            f.input(BoardEventKind::Ask, "status?", "own"),
        )
        .unwrap()
        .result
        .event;

    let read = f.store.ack(
        &Caller::Person,
        &BoardAckInput {
            board_id: f.board.clone(),
            event_id: ask.event_id.clone(),
            state: BoardDeliveryState::Read,
        },
    );
    assert!(matches!(read, Err(BoardError::InvalidInput(_))), "{read:?}");
    assert!(matches!(
        resolve(&f, &progress.event_id),
        Err(BoardError::InvalidInput(_))
    ));
    assert!(matches!(
        resolve(&f, &own.event_id),
        Err(BoardError::InvalidInput(_))
    ));
    assert!(matches!(
        resolve(&f, &BoardEventId::new("bev_missing")),
        Err(BoardError::InvalidInput(_))
    ));
    // An urgent routine post asks for the person too.
    let mut urgent = f.input(BoardEventKind::Progress, "prod is down", "u1");
    urgent.urgent = true;
    let urgent = f.post_input(&worker, urgent).unwrap().result.event;
    assert!(resolve(&f, &urgent.event_id).is_ok());
}

#[test]
fn a_person_resolve_leaves_deliveries_alone() {
    let f = fixture();
    let (worker, _) = f.child("thr_worker");
    let mut ask = f.input(BoardEventKind::Ask, "may I deploy?", "a1");
    ask.to = vec![owner_member(&f)];
    let ask = f.post_input(&worker, ask).unwrap();
    assert_eq!(ask.deliveries.len(), 1, "the owner gets the ask");
    resolve(&f, &ask.result.event.event_id).unwrap();
    assert_eq!(f.store.pending_deliveries(&f.board).unwrap().len(), 1);
}

#[test]
fn a_person_resolve_never_adds_an_answer_target_even_after_restart() {
    let mut f = fixture();
    let (worker, _) = f.child("thr_worker");
    f.store
        .channel(
            &worker,
            &BoardChannelInput {
                board_id: f.board.clone(),
                op: BoardChannelOp::Subscribe,
                channel: Some("bugs".into()),
                topic: None,
                member_id: None,
                include_archived: false,
            },
        )
        .unwrap();
    let mut ask = f.input(BoardEventKind::Ask, "anyone seen this?", "a1");
    ask.channel = Some("bugs".into());
    let ask = f.post_input(&worker, ask).unwrap().result.event;
    resolve(&f, &ask.event_id).unwrap();
    let summary = f.store.summary(&f.board).unwrap().unwrap();
    let wait = BoardWaitInput {
        board_id: f.board.clone(),
        epoch: summary.epoch,
        after_seq: summary.high_water,
        filter: BoardWaitFilter::default(),
        timeout_ms: None,
        until_answer_to: Some(ask.event_id.clone()),
    };
    // Nobody else subscribed to #bugs: the owner must not become a target through the resolve.
    assert!(matches!(
        f.store.wait(&worker, &wait),
        Err(BoardError::InvalidInput(_))
    ));
    f.reopen();
    assert!(matches!(
        f.store.wait(&worker, &wait),
        Err(BoardError::InvalidInput(_))
    ));
}

#[test]
fn only_person_reads_carry_resolved_receipts_and_agent_acks_count() {
    let f = fixture();
    let (worker, member) = f.child("thr_worker");
    let (helper, _) = f.child("thr_helper");
    let mut ask = f.input(BoardEventKind::Ask, "review my diff?", "a1");
    ask.to = vec![member.member_id.clone()];
    let ask = f.post_input(&helper, ask).unwrap().result.event;
    // The recipient agent resolves it through board.ack, as before.
    f.store
        .ack(
            &worker,
            &BoardAckInput {
                board_id: f.board.clone(),
                event_id: ask.event_id.clone(),
                state: BoardDeliveryState::Resolved,
            },
        )
        .unwrap();
    assert_eq!(
        resolved_ids(&f.read_all(&Caller::Person)),
        std::slice::from_ref(&ask.event_id)
    );
    assert!(f.read_all(&worker).resolved_receipts.is_empty());
    let compact = f
        .store
        .read(
            &Caller::Person,
            &BoardReadInput {
                board_id: f.board.clone(),
                epoch: None,
                after_seq: None,
                limit: None,
                query: None,
                tail: None,
                seqs: vec![],
                channel: None,
                compact: true,
            },
        )
        .unwrap();
    assert!(compact.resolved_receipts.is_empty());
}

#[test]
fn a_board_with_a_person_resolution_writes_a_snapshot_older_stores_refuse() {
    let mut f = fixture();
    let (worker, _) = f.child("thr_worker");
    let state = f.dir.path().join("thr_owner/board/state.json");
    let version = |f: &Fixture| {
        f.store.flush().unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
        raw["v"].as_u64().unwrap()
    };
    let blocked = f
        .post_input(
            &worker,
            f.input(BoardEventKind::Blocked, "need a key", "b1"),
        )
        .unwrap()
        .result
        .event;
    assert_eq!(version(&f), 1, "no resolution yet: older stores read it");
    resolve(&f, &blocked.event_id).unwrap();
    let later = f
        .post(&worker, "after the resolve", "p1")
        .unwrap()
        .result
        .event;
    // A store before this change reads only v1 snapshots (anything newer is a future format:
    // read-only), so it cannot skip the person record during recovery and lose `later` from its reads.
    assert_eq!(version(&f), 2);
    f.reopen();
    let read = f.read_all(&Caller::Person);
    assert!(read.events.iter().any(|e| e.event_id == later.event_id));
    assert_eq!(resolved_ids(&read), std::slice::from_ref(&blocked.event_id));
    assert!(!f.store.summary(&f.board).unwrap().unwrap().read_only);
}

#[test]
fn a_v2_plan_file_is_still_a_future_format() {
    let mut f = fixture();
    f.post(&Caller::Person, "kept", "k").unwrap();
    f.store.flush().unwrap();
    let path = f.dir.path().join("thr_owner/board/plan.json");
    let mut plan: serde_json::Value = snapshot::read(&path).unwrap();
    plan["v"] = serde_json::json!(2);
    snapshot::write(&path, &plan).unwrap();
    f.reopen();
    assert!(f.store.summary(&f.board).unwrap().unwrap().read_only);
}
