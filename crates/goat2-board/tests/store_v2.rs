//! Board v2 through the file store, including restart, replay and compaction.
mod common;

use BoardChannelOp::*;
use common::*;
use goat2_board::{
    AuthenticatedPrincipal as Caller, BoardError, BoardResult,
    limits::IDEMPOTENCY_WINDOW_MS,
    store::{BoardStore, snapshot},
};
use goat2_contracts::*;

fn channel(
    f: &Fixture,
    actor: &Caller,
    op: BoardChannelOp,
    name: &str,
    target: Option<&str>,
) -> BoardResult<BoardChannelResult> {
    f.store.channel(
        actor,
        &BoardChannelInput {
            board_id: f.board.clone(),
            op,
            channel: Some(name.into()),
            topic: None,
            member_id: target.map(str::to_owned),
            include_archived: false,
        },
    )
}

fn members(f: &Fixture) -> BoardMembersResult {
    f.store
        .members(
            &Caller::Person,
            &BoardMembersInput {
                board_id: f.board.clone(),
                include_inactive: false,
            },
        )
        .unwrap()
}

fn entry(f: &Fixture, id: &BoardMemberId) -> BoardRosterEntry {
    members(f)
        .roster
        .into_iter()
        .find(|e| &e.member_id == id)
        .unwrap()
}

fn wait(f: &Fixture) -> BoardWaitInput {
    let summary = f.store.summary(&f.board).unwrap().unwrap();
    BoardWaitInput {
        board_id: f.board.clone(),
        epoch: summary.epoch,
        after_seq: summary.high_water,
        filter: BoardWaitFilter::default(),
        timeout_ms: None,
        until_answer_to: None,
    }
}

fn park(f: &Fixture, caller: &Caller, input: &BoardWaitInput) -> BoardWaiterView {
    let BoardWaitResult::Parked { waiter } = f.store.wait(caller, input).unwrap() else {
        panic!("expected a parked wait")
    };
    waiter
}

fn post(f: &Fixture, key: &str, to: &[&str]) -> BoardPostInput {
    let mut input = f.input(BoardEventKind::Progress, key, key);
    input.to = to.iter().map(|id| BoardMemberId::new(*id)).collect();
    input
}

fn read(f: &Fixture) -> BoardReadInput {
    BoardReadInput {
        board_id: f.board.clone(),
        epoch: None,
        after_seq: None,
        limit: None,
        query: None,
        tail: None,
        seqs: vec![],
        channel: None,
        compact: false,
    }
}

#[test]
fn doorbell_silences_peers_and_respects_filter_precedence() {
    let mut f = fixture();
    let (a, ma) = f.child("thr_a");
    let (b, _) = f.child("thr_b");
    let mut input = wait(&f);
    let parked = park(&f, &a, &input);
    assert_eq!(parked.filter.scope, Some(BoardWaitScope::Doorbell));
    assert_eq!(parked.filter.channels, ["main"]);
    assert!(f.post(&b, "peer", "p").unwrap().woken.is_empty());
    f.reopen();
    assert!(f.store.pending_wakes(&f.board).unwrap().is_empty());
    input.filter.mentions_only = Some(false);
    assert!(matches!(
        f.store.wait(&a, &input).unwrap(),
        BoardWaitResult::Ready { .. }
    ));
    assert_eq!(entry(&f, &ma.member_id).last_read_seq, input.after_seq + 1);
    input.filter.addressed_to_me = true;
    assert_eq!(
        park(&f, &a, &input).filter.scope,
        Some(BoardWaitScope::Mentions)
    );
    assert!(
        f.post(&f.owner_caller(), "owner", "o")
            .unwrap()
            .woken
            .is_empty()
    );
    assert_eq!(
        f.post_input(&b, post(&f, "direct", &[ma.member_id.as_str()]))
            .unwrap()
            .woken
            .len(),
        1
    );
    input = wait(&f);
    input.filter.urgent_only = true;
    input.filter.kinds = vec![BoardEventKind::Blocked];
    park(&f, &a, &input);
    let mut urgent = f.input(BoardEventKind::Ask, "ask", "ask");
    urgent.urgent = true;
    assert!(f.post_input(&b, urgent.clone()).unwrap().woken.is_empty());
    urgent.client_request_id = "blocked".into();
    urgent.kind = BoardEventKind::Blocked;
    assert_eq!(f.post_input(&b, urgent).unwrap().woken.len(), 1);
}

#[test]
fn done_closes_sync_wait_suppresses_peer_and_broadcast_and_owner_revives() {
    let mut f = fixture();
    let (a, ma) = f.child("thr_a");
    let (b, mb) = f.child("thr_b");
    let mut ask = post(&f, "ask", &[mb.member_id.as_str()]);
    ask.kind = BoardEventKind::Ask;
    let asked = f.post_input(&a, ask).unwrap();
    let mut input = wait(&f);
    input.until_answer_to = Some(asked.result.event.event_id);
    park(&f, &a, &input);
    assert_eq!(f.store.wait_edge_count(), 1);
    let done = f
        .post_input(&a, f.input(BoardEventKind::Done, "done", "done"))
        .unwrap();
    assert_eq!(f.store.wait_edge_count(), 0);
    f.reopen();
    let row = entry(&f, &ma.member_id);
    assert_eq!(row.status, BoardMemberStatus::Done);
    assert_eq!(row.last_post_seq, Some(done.result.event.seq));
    assert!(row.muted);
    let mut input = wait(&f);
    input.filter.mentions_only = Some(false);
    assert_eq!(
        park(&f, &a, &input).filter.scope,
        Some(BoardWaitScope::Authority)
    );
    let mut broadcast = post(&f, "everyone", &[]);
    broadcast.broadcast = true;
    let all = f.post_input(&f.owner_caller(), broadcast).unwrap();
    assert!(all.woken.is_empty());
    assert!(all.deliveries.iter().all(|d| d.member_id != ma.member_id));
    let mut peer = post(&f, "peer", &[ma.member_id.as_str()]);
    peer.kind = BoardEventKind::Ask;
    let quiet = f.post_input(&b, peer.clone()).unwrap();
    assert!(quiet.deliveries.is_empty() && quiet.woken.is_empty());
    assert_eq!(quiet.result.unwoken, member_ids(&[&ma]));
    let mut sync = wait(&f);
    sync.until_answer_to = Some(quiet.result.event.event_id);
    assert!(matches!(
        f.store.wait(&b, &sync),
        Err(BoardError::InvalidInput(_))
    ));
    let owner = f
        .post_input(
            &f.owner_caller(),
            post(&f, "revive", &[ma.member_id.as_str()]),
        )
        .unwrap();
    assert_eq!(owner.woken.len(), 1);
    assert_eq!(owner.deliveries[0].member_id, ma.member_id);
    assert!(!entry(&f, &ma.member_id).muted);
    f.reopen();
    assert_eq!(
        f.post_input(&b, peer).unwrap().result.unwoken,
        member_ids(&[&ma])
    );
}

#[test]
fn channel_delivery_frozen_wait_and_archival_survive_compaction() {
    let mut f = fixture();
    let (a, ma) = f.child("thr_a");
    let (b, _) = f.child("thr_b");
    let owner = f.owner_caller();
    channel(&f, &b, Create, "#Build", None).unwrap();
    channel(&f, &a, Subscribe, "@#build", None).unwrap();
    channel(&f, &owner, Subscribe, "build", None).unwrap();
    assert!(matches!(
        channel(&f, &a, Unsubscribe, "build", Some("@owner")),
        Err(BoardError::Forbidden(_))
    ));
    assert!(matches!(
        channel(&f, &a, Archive, "build", None),
        Err(BoardError::Forbidden(_))
    ));
    let posted = f.post_input(&b, post(&f, "one", &["@#BUILD"])).unwrap();
    assert_eq!(posted.result.event.channel.as_deref(), Some("build"));
    assert!(posted.result.event.to.is_empty() && !posted.wake_owner);
    assert_eq!(posted.deliveries.len(), 1);
    assert_eq!(posted.deliveries[0].member_id, ma.member_id);
    f.store
        .mark_accepted(&f.board, &posted.result.event.event_id, &ma.member_id)
        .unwrap();
    let parked = park(&f, &a, &wait(&f));
    assert_eq!(parked.filter.channels, ["main", "build"]);
    channel(&f, &a, Unsubscribe, "build", None).unwrap();
    let second = f.post_input(&b, post(&f, "two", &["#build"])).unwrap();
    assert!(second.deliveries.is_empty());
    assert_eq!(second.woken[0].0, parked);
    assert!(f.store.compact(&f.board, 1).unwrap() > 1);
    f.reopen();
    assert_eq!(f.store.pending_wakes(&f.board).unwrap()[0].0, parked);
    assert_eq!(entry(&f, &ma.member_id).channels, ["main"]);
    let list = channel(&f, &a, List, "", None).unwrap();
    assert_eq!(list.channels[0].name, "build");
    assert_eq!(
        list.channels_revision,
        f.store
            .summary(&f.board)
            .unwrap()
            .unwrap()
            .channels_revision
    );
    channel(&f, &owner, Archive, "build", None).unwrap();
    f.reopen();
    assert!(members(&f).channels.is_empty());
    assert!(channel(&f, &a, Subscribe, "build", None).is_err());
    assert!(channel(&f, &a, Create, "build", None).is_err());
    assert!(f.post_input(&b, post(&f, "three", &["#build"])).is_err());
    assert!(
        f.post_input(&b, post(&f, "two", &["#build"]))
            .unwrap()
            .result
            .replayed
    );
}

#[test]
fn aliases_resolve_before_loop_check_and_after_raw_idempotency() {
    let mut f = fixture();
    let (a, ma) = f.child("thr_a");
    let (b, _) = f.child("thr_b");
    f.store
        .set_member_alias(&f.board, &ma.member_id, Some("@Ada".into()))
        .unwrap();
    f.store
        .set_member_host(&f.board, &ma.member_id, Some("work".into()))
        .unwrap();
    channel(&f, &f.owner_caller(), Subscribe, "build", Some("@aDa")).unwrap();
    let row = entry(&f, &ma.member_id);
    assert_eq!(row.host_name.as_deref(), Some("work"));
    assert_eq!(row.channels, ["main", "build"]);
    assert_eq!(row.alias.as_deref(), Some("ada"));
    let raw = post(
        &f,
        "root",
        &["@ADA", ma.member_id.as_str(), "@Owner", "#build"],
    );
    let event = f.post_input(&b, raw.clone()).unwrap().result.event;
    assert_eq!(event.to.len(), 2);
    assert_eq!(event.to[0], ma.member_id);
    assert_eq!(entry(&f, &event.to[1]).thread_key, f.owner);
    let mut reply = post(&f, "reply", &[ma.member_id.as_str()]);
    reply.reply_to = Some(event.event_id.clone());
    assert!(matches!(
        f.post_input(&b, reply),
        Err(BoardError::Cooldown { .. })
    ));
    f.store
        .leave(
            &a,
            &BoardLeaveInput {
                board_id: f.board.clone(),
            },
        )
        .unwrap();
    f.reopen();
    assert!(members(&f).channels[0].subscribers.is_empty());
    assert_eq!(f.post_input(&b, raw.clone()).unwrap().result.event, event);
    let mut changed = raw;
    changed.to.remove(0);
    assert!(matches!(
        f.post_input(&b, changed),
        Err(BoardError::IdempotencyConflict { .. })
    ));
    let join = BoardJoinInput {
        board_id: f.board.clone(),
        alias: Some("ada".into()),
        channels: vec!["#docs".into(), "main".into()],
    };
    assert!(f.store.join(&a, &join).is_err());
    assert_eq!(members(&f).members.len(), 2);
    f.clock.advance(IDEMPOTENCY_WINDOW_MS);
    let m = f.store.join(&a, &join).unwrap().membership;
    assert_eq!(m.channels, ["main", "docs"]);
    assert_ne!(m.member_id, ma.member_id);
    for bad in [
        "#42",
        "#main",
        "@#MAIN",
        "@unknown",
        "@system",
        "@@ada",
        "bmb_missing",
    ] {
        assert!(
            matches!(
                f.post_input(&b, post(&f, "bad", &[bad])),
                Err(BoardError::InvalidInput(_))
            ),
            "{bad}"
        );
    }
    assert!(
        f.post_input(&b, post(&f, "conflict", &["#docs", "#build"]))
            .is_err()
    );
    let mut input = post(&f, "main", &[]);
    input.channel = Some("#MAIN".into());
    assert_eq!(f.post_input(&b, input).unwrap().result.event.channel, None);
}

#[test]
fn precise_reads_filter_sort_clip_and_advance_without_journaling() {
    let mut f = fixture();
    let (a, m) = f.child("thr_read");
    channel(&f, &a, Create, "docs", None).unwrap();
    let one = f
        .post(&Caller::Person, "first", "one")
        .unwrap()
        .result
        .event;
    let mut input = post(&f, "two", &["#docs"]);
    input.outcome_id = Some("outcome".into());
    input.text = "안녕\n\"".repeat(950);
    let two = f.post_input(&Caller::Person, input).unwrap().result.event;
    let three = f
        .post(&Caller::Person, "last", "three")
        .unwrap()
        .result
        .event;
    let journal = f.dir.path().join("thr_owner/board/board.jsonl");
    let bytes = std::fs::metadata(&journal).unwrap().len();
    let mut r = read(&f);
    r.tail = Some(1);
    r.channel = Some("#Docs".into());
    assert_eq!(
        f.store.read(&a, &r).unwrap().events,
        std::slice::from_ref(&two)
    );
    assert_eq!(entry(&f, &m.member_id).last_read_seq, two.seq);
    r.channel = Some("#main".into());
    r.query = Some("FiRsT".into());
    assert_eq!(
        f.store.read(&a, &r).unwrap().events,
        std::slice::from_ref(&one)
    );
    assert_eq!(entry(&f, &m.member_id).last_read_seq, two.seq);
    r.seqs = vec![three.seq, one.seq, 0, one.seq, two.seq, 999];
    assert!(f.store.read(&a, &r).is_err());
    r.tail = None;
    r.query = None;
    let subset = f.store.read(&a, &r).unwrap();
    assert_eq!(subset.events, [one.clone(), three.clone()]);
    assert_eq!(subset.unavailable_seqs, [0, two.seq, 999]);
    r.channel = Some("*".into());
    r.compact = true;
    let bounded = f.store.read(&a, &r).unwrap();
    assert!(serde_json::to_vec(&bounded).unwrap().len() <= BOARD_READ_COMPACT_MAX_BYTES);
    assert!(bounded.more);
    assert_eq!(bounded.next_after_seq, two.seq);
    let clipped = bounded.events.last().unwrap();
    assert_eq!(clipped.outcome_id.as_deref(), Some("outcome"));
    let (prefix, suffix) = clipped.text.split_once("… [clipped ").unwrap();
    assert!(two.text.starts_with(prefix));
    assert_eq!(suffix, format!("{} bytes]", two.text.len() - prefix.len()));
    r.epoch = Some(one.epoch.clone());
    r.after_seq = Some(bounded.next_after_seq);
    assert!(f.store.read(&a, &r).is_err());
    r.seqs.clear();
    assert_eq!(
        f.store.read(&a, &r).unwrap().events,
        std::slice::from_ref(&three)
    );
    r.tail = Some(2);
    assert!(f.store.read(&a, &r).is_err());
    assert_eq!(std::fs::metadata(journal).unwrap().len(), bytes);
    f.store.compact(&f.board, 1).unwrap();
    f.reopen();
    assert_eq!(entry(&f, &m.member_id).last_read_seq, three.seq);
    let r = BoardReadInput {
        seqs: vec![one.seq, two.seq, three.seq],
        ..read(&f)
    };
    assert_eq!(
        f.store.read(&a, &r).unwrap().unavailable_seqs,
        [one.seq, two.seq]
    );
}

#[test]
fn v1_snapshot_and_later_channel_journal_recover_in_order() {
    let mut f = fixture();
    let (a, ma) = f.child("thr_reader");
    f.store.flush().unwrap();
    let path = f.dir.path().join("thr_owner/board/state.json");
    let mut old: serde_json::Value = snapshot::read(&path).unwrap();
    let state = old["state"].as_object_mut().unwrap();
    for field in [
        "channels",
        "channelsRevision",
        "aliases",
        "mutedMembers",
        "doneMembers",
        "lastPostSeqByMember",
        "readCursors",
        "releasedAliases",
    ] {
        assert!(state.remove(field).is_some());
    }
    snapshot::write(&path, &old).unwrap();
    f.reopen();
    assert_eq!(
        f.store
            .summary(&f.board)
            .unwrap()
            .unwrap()
            .channels_revision,
        0
    );
    channel(&f, &a, Subscribe, "build", None).unwrap();
    f.store
        .set_member_alias(&f.board, &ma.member_id, Some("worker".into()))
        .unwrap();
    let first = f
        .post_input(&Caller::Person, post(&f, "first", &["#build"]))
        .unwrap();
    channel(&f, &a, Unsubscribe, "build", None).unwrap();
    let second = f
        .post_input(&Caller::Person, post(&f, "second", &["#build"]))
        .unwrap();
    assert!(second.deliveries.is_empty());
    f.reopen();
    // Restore only the pre-operation snapshot so the entire suffix replays from disk.
    snapshot::write(&path, &old).unwrap();
    let pending = f.store.pending_deliveries(&f.board).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].event_id, first.result.event.event_id);
    assert_eq!(entry(&f, &ma.member_id).alias.as_deref(), Some("worker"));
    assert_eq!(entry(&f, &ma.member_id).channels, ["main"]);
    assert_eq!(
        f.store
            .summary(&f.board)
            .unwrap()
            .unwrap()
            .channels_revision,
        4
    );
}

#[test]
fn invalid_joins_do_not_mutate_memberships_and_alias_changes_are_guarded() {
    let mut f = fixture();
    let external = Caller::thread(ThreadId::new("thr_ext"), BoardTrustPartition::External);
    let mut join = BoardJoinInput {
        board_id: f.board.clone(),
        alias: Some("visitor".into()),
        channels: vec![],
    };
    assert!(matches!(
        f.store.join(&external, &join),
        Err(BoardError::Forbidden(_))
    ));
    let caller = Caller::personal_thread(ThreadId::new("thr_join"));
    for invalid in [
        "owner",
        "@ALL",
        "main",
        "person",
        "system",
        "#docs",
        "4",
        "ᄀ",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        join.alias = Some(invalid.into());
        assert!(f.store.join(&caller, &join).is_err());
    }
    join.alias = Some("worker".into());
    join.channels = vec!["docs".into(), "#42".into()];
    assert!(f.store.join(&caller, &join).is_err());
    assert_eq!(members(&f).members.len(), 1);
    assert!(members(&f).channels.is_empty());
    join.channels.clear();
    let id = f.store.join(&caller, &join).unwrap().membership.member_id;
    let (_, other) = f.child("thr_other");
    assert!(
        f.store
            .set_member_alias(&f.board, &other.member_id, Some("worker".into()))
            .is_err()
    );
    f.clock.advance(1000);
    f.store.set_member_alias(&f.board, &id, None).unwrap();
    f.reopen();
    f.clock.advance(IDEMPOTENCY_WINDOW_MS - 1);
    assert!(
        f.store
            .set_member_alias(&f.board, &other.member_id, Some("worker".into()))
            .is_err()
    );
    f.clock.advance(1);
    f.store
        .set_member_alias(&f.board, &other.member_id, Some("worker".into()))
        .unwrap();
}

#[test]
fn channel_capacity_and_recipient_caps_are_enforced_before_post() {
    let f = fixture();
    let owner = f.owner_caller();
    let mut ids = Vec::new();
    for i in 0..=BOARD_BROADCAST_MAX_MEMBERS {
        let (caller, m) = f.child(&format!("thr_test_{i}"));
        channel(&f, &caller, Subscribe, "team", None).unwrap();
        ids.push(m.member_id);
    }
    let mut direct = post(&f, "too_many", &[]);
    direct.to = ids;
    assert!(f.post_input(&owner, direct).is_err());
    assert!(matches!(
        f.post_input(&owner, post(&f, "team", &["#team"])),
        Err(BoardError::BroadcastDenied { .. })
    ));
    for i in 1..BOARD_MAX_CHANNELS {
        channel(&f, &owner, Create, &format!("c{i}"), None).unwrap();
    }
    channel(&f, &owner, Archive, "team", None).unwrap();
    for op in [Create, Subscribe] {
        assert!(channel(&f, &owner, op, "overflow", None).is_err());
    }
    for op in [Create, Archive, Unsubscribe] {
        assert!(channel(&f, &owner, op, "#main", None).is_err());
    }
}

#[test]
fn channel_wait_is_selective_but_direct_and_emergency_cross_channels() {
    let f = fixture();
    let (a, ma) = f.child("thr_a");
    let (b, _) = f.child("thr_b");
    let (c, _) = f.child("thr_c");
    channel(&f, &a, Subscribe, "docs", None).unwrap();
    channel(&f, &c, Subscribe, "build", None).unwrap();
    park(&f, &a, &wait(&f));
    park(&f, &c, &wait(&f));
    let docs = f.post_input(&b, post(&f, "docs", &["#docs"])).unwrap();
    assert_eq!(docs.woken.len(), 1);
    assert_eq!(docs.woken[0].0.member_id, ma.member_id);
    let mut input = wait(&f);
    input.filter.channel = Some("#DOCS".into());
    assert_eq!(park(&f, &a, &input).filter.channels, ["docs"]);
    // C still has its default wait, which includes main. Only C should hear the person.
    let main = f.post(&Caller::Person, "first main", "first-main").unwrap();
    assert_eq!(main.woken.len(), 1);
    assert_eq!(Some(&main.woken[0].1), c.thread_key());
    let mut build = wait(&f);
    build.filter.channel = Some("build".into());
    assert_eq!(park(&f, &c, &build).filter.channels, ["build"]);
    assert!(
        f.post(&Caller::Person, "main", "main")
            .unwrap()
            .woken
            .is_empty()
    );
    let direct = f
        .post_input(&b, post(&f, "direct", &["#build", ma.member_id.as_str()]))
        .unwrap();
    assert_eq!(direct.deliveries.len(), 1);
    assert_eq!(direct.deliveries[0].member_id, ma.member_id);
    assert!(
        direct
            .woken
            .iter()
            .any(|(w, _)| w.member_id == ma.member_id)
    );
    f.post_input(&a, f.input(BoardEventKind::Done, "done", "done"))
        .unwrap();
    park(&f, &a, &wait(&f));
    let quiet = f.post_input(&b, post(&f, "quiet", &["#docs"])).unwrap();
    assert!(quiet.woken.is_empty() && quiet.deliveries.is_empty());
    let mut emergency = post(&f, "sos", &["#build", ma.member_id.as_str()]);
    emergency.kind = BoardEventKind::Emergency;
    let out = f.post_input(&b, emergency).unwrap();
    assert!(out.woken.iter().any(|(w, _)| w.member_id == ma.member_id));
    assert_eq!(entry(&f, &ma.member_id).status, BoardMemberStatus::Waiting);
}

#[test]
fn precise_sequences_never_reveal_pre_join_events_and_limit_is_enforced() {
    let f = fixture();
    let before = f
        .post(&Caller::Person, "before", "before")
        .unwrap()
        .result
        .event;
    let caller = Caller::personal_thread(ThreadId::new("thr_late"));
    let joined = f
        .store
        .join(
            &caller,
            &BoardJoinInput {
                board_id: f.board.clone(),
                alias: None,
                channels: vec![],
            },
        )
        .unwrap();
    let mut r = read(&f);
    r.seqs = vec![before.seq, joined.membership.joined_at_seq];
    let result = f.store.read(&caller, &r).unwrap();
    assert_eq!(result.unavailable_seqs, [before.seq]);
    assert_eq!(result.events.len(), 1);
    assert_eq!(result.events[0].seq, joined.membership.joined_at_seq);
    r.seqs = vec![1; BOARD_READ_MAX_LIMIT as usize + 1];
    assert!(matches!(
        f.store.read(&caller, &r),
        Err(BoardError::InvalidInput(_))
    ));
    r.seqs = vec![u64::MAX];
    assert!(matches!(
        f.store.read(&caller, &r),
        Err(BoardError::InvalidInput(_))
    ));
}

#[test]
fn owner_done_never_silences_emergency_or_ask_targets() {
    let f = fixture();
    let owner = f.owner_caller();
    let (worker, mw) = f.child("thr_worker");
    let (worker2, mw2) = f.child("thr_worker_2");
    f.post_input(&owner, f.input(BoardEventKind::Done, "owner-done", "done"))
        .unwrap();
    let owner_member = members(&f)
        .members
        .into_iter()
        .find(|m| m.origin == goat2_contracts::BoardMembershipOrigin::Owner)
        .unwrap();
    assert!(!owner_member.muted);
    let mut emergency = f.input(BoardEventKind::Emergency, "sos", "urgent help");
    emergency.to.clear();
    let out = f.post_input(&worker, emergency).unwrap();
    assert!(out.wake_owner);
    assert!(
        out.deliveries
            .iter()
            .any(|d| d.member_id == owner_member.member_id)
    );
    let ask = f
        .post_input(
            &worker,
            f.input(BoardEventKind::Ask, "ask-1", "need signoff"),
        )
        .unwrap()
        .result
        .event;
    let mut w = wait(&f);
    w.after_seq = ask.seq;
    w.until_answer_to = Some(ask.event_id.clone());
    assert!(matches!(
        f.store.wait(&worker, &w).unwrap(),
        BoardWaitResult::Parked { .. }
    ));
    // Owner's own parked untilAnswerTo wait keeps its wait-graph edge across owner done,
    // so a crossed synchronous wait from worker2 back to owner is still refused.
    let _ = mw;
    let mut owner_ask_in = f.input(BoardEventKind::Ask, "owner-ask", "status?");
    owner_ask_in.to = vec![mw2.member_id.into()];
    let owner_ask = f.post_input(&owner, owner_ask_in).unwrap().result.event;
    let mut ow = wait(&f);
    ow.after_seq = owner_ask.seq;
    ow.until_answer_to = Some(owner_ask.event_id);
    assert!(matches!(
        f.store.wait(&owner, &ow).unwrap(),
        BoardWaitResult::Parked { .. }
    ));
    f.post_input(
        &owner,
        f.input(BoardEventKind::Done, "owner-done-2", "done again"),
    )
    .unwrap();
    let worker_ask = f
        .post_input(
            &worker2,
            f.input(BoardEventKind::Ask, "worker-ask-2", "ping"),
        )
        .unwrap()
        .result
        .event;
    let mut ww = wait(&f);
    ww.after_seq = worker_ask.seq;
    ww.until_answer_to = Some(worker_ask.event_id);
    assert!(matches!(
        f.store.wait(&worker2, &ww),
        Err(BoardError::CrossedDeadlock { .. })
    ));
}

#[test]
fn until_answer_to_matches_reply_before_kind_and_channel_filters() {
    let f = fixture();
    let (a, _) = f.child("thr_a");
    let (b, _) = f.child("thr_b");
    channel(&f, &a, Create, "other", None).unwrap();
    let ask = f
        .post_input(&a, f.input(BoardEventKind::Ask, "ask-1", "question"))
        .unwrap()
        .result
        .event;
    let mut w = wait(&f);
    w.after_seq = ask.seq;
    w.until_answer_to = Some(ask.event_id.clone());
    w.filter.kinds = vec![BoardEventKind::Progress];
    w.filter.channels = vec!["other".into()];
    let parked = park(&f, &a, &w);
    let mut ans = f.input(BoardEventKind::Answer, "ans-1", "reply");
    ans.reply_to = Some(ask.event_id);
    let out = f.post_input(&b, ans).unwrap();
    assert!(
        out.woken
            .iter()
            .any(|(id, _)| id.waiter_id == parked.waiter_id)
    );
}

#[test]
fn legacy_v1_done_recovers_identically_and_reserved_channel_and_bounds_enforced() {
    let mut f = fixture();
    let (a, ma) = f.child("thr_a");
    assert!(matches!(
        channel(&f, &a, Create, "all", None),
        Err(BoardError::InvalidInput(_))
    ));
    let mut bad_topic = BoardChannelInput {
        board_id: f.board.clone(),
        op: Create,
        channel: Some("longtopic".into()),
        topic: Some("x".repeat(257)),
        member_id: None,
        include_archived: false,
    };
    assert!(matches!(
        f.store.channel(&a, &bad_topic),
        Err(BoardError::InvalidInput(_))
    ));
    bad_topic.op = Subscribe;
    assert!(matches!(
        f.store.channel(&a, &bad_topic),
        Err(BoardError::InvalidInput(_))
    ));
    bad_topic.op = Create;
    bad_topic.topic = Some("ok".into());
    f.store.channel(&a, &bad_topic).unwrap();
    let mut bad_outcome = f.input(BoardEventKind::Progress, "bad-out", "hi");
    bad_outcome.outcome_id = Some("o".repeat(65));
    assert!(matches!(
        f.post_input(&a, bad_outcome),
        Err(BoardError::InvalidInput(_))
    ));
    // Simulate a pre-v2 journal line for kind:"done" (no autoMute field) and verify
    // reopening cleanly (without a snapshot) is writable and produces identical unmuted state.
    let done = f
        .post_input(&a, f.input(BoardEventKind::Done, "v2-done", "done"))
        .unwrap();
    assert!(entry(&f, &ma.member_id).muted);
    let dir = f.dir.path().join(f.owner.as_str()).join("board");
    let journal_path = dir.join("board.jsonl");
    // Drop the live store handle before editing board.jsonl so Drop does not overwrite state.json.
    let fresh = common::open_store(f.dir.path(), &f.clock);
    drop(std::mem::replace(&mut f.store, fresh));
    let raw = std::fs::read_to_string(&journal_path).unwrap();
    let v1_raw = raw
        .replace("\"autoMute\":true,", "")
        .replace(",\"autoMute\":true", "");
    assert_ne!(raw, v1_raw, "v2 done must persist autoMute:true");
    std::fs::write(&journal_path, v1_raw).unwrap();
    let _ = std::fs::remove_file(dir.join("state.json"));
    f.reopen();
    assert!(
        !entry(&f, &ma.member_id).muted,
        "legacy v1 done in journal tail must match v1 snapshot (not retroactively mute)"
    );
    // Confirm the reopened board is writable (not read-only).
    f.post_input(
        &a,
        f.input(
            BoardEventKind::Progress,
            "after-v1-reopen",
            "still writable",
        ),
    )
    .unwrap();
    let _ = done;
}
