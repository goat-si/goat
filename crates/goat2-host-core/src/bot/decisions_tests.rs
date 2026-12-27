//! Decision items: request items, pagination and the remote inbox merge.

use super::*;

#[test]
fn ids() {
    assert_eq!(
        parse_id("pending:thr_1:ask_2"),
        Some((ThreadId::new("thr_1"), RequestId::new("ask_2")))
    );
    assert_eq!(parse_id("decision:thr_1:"), None);
    assert_eq!(parse_id("other:thr_1:x"), None);
}

fn line(seq: u64, event: LogEvent) -> goat2_contracts::LogLine {
    goat2_contracts::LogLine::new(seq, "2026-11-30T00:00:00Z", event)
}

fn done(run: &str, item: &str, text: &str) -> LogEvent {
    LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted::new(
        run.into(),
        crate::engine::fake::assistant_item(&ThreadId::new("thr"), &item.into(), "turn", text),
        None,
    )))
}

fn opened(request: &str, run: Option<&str>, item: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: request.into(),
        run_id: run.map(Into::into),
        item_id: Some(item.into()),
        kind: RequestKind::Approval,
        summary: String::new(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn text_of(found: Option<&goat2_contracts::ItemCompleted>) -> Option<&str> {
    match &found?.item.body {
        TurnItemBody::AssistantMessage { text, .. } => Some(text),
        _ => None,
    }
}

/// Item ids repeat across runs (an ACP agent relaunched on its session numbers its turns from
/// 1 again): a run's request takes its own run's item, a thread-level one the newest at or
/// before its request.opened; neither takes a later run's item with the same id.
#[test]
fn a_request_takes_its_own_item_when_ids_repeat() {
    let run_1 = opened("req-1", Some("run-1"), "x");
    let thread_level = opened("req-t", None, "x");
    let lines = vec![
        line(1, done("run-1", "x", "first")),
        line(2, LogEvent::RequestOpened(run_1.clone())),
        line(3, done("run-2", "x", "second")),
        line(4, LogEvent::RequestOpened(thread_level.clone())),
        line(5, done("run-3", "x", "third")),
    ];
    assert_eq!(text_of(request_item(&lines, &run_1)), Some("first"));
    assert_eq!(text_of(request_item(&lines, &thread_level)), Some("second"));
    // A run without that item has none (never another run's).
    assert_eq!(
        text_of(request_item(&lines, &opened("req-9", Some("run-9"), "x"))),
        None
    );
    assert_eq!(
        text_of(request_item(&lines, &opened("req-1", Some("run-1"), "y"))),
        None
    );
}

fn decision_item(id: &str, created_at: &str) -> DecisionItem {
    DecisionItem {
        machine: None,
        kind: Some(RequestKind::Decision),
        bot_id: None,
        counted: true,
        dock: None,
        id: id.into(),
        source: DecisionSource::Decision,
        from: DecisionFrom {
            thread_id: Some("thr-1".into()),
            thread_title: Some("t".into()),
            parent_thread_id: None,
            parent_thread_title: None,
        },
        title: format!("title {id}"),
        context: String::new(),
        options: Vec::new(),
        recommended: None,
        expires_at: None,
        status: DecisionStatus::Open,
        answer: None,
        answered_by: None,
        answered_by_label: None,
        created_at: created_at.into(),
        updated_at: created_at.into(),
        human_required: false,
        routed_to: None,
        escalation: None,
        pending: None,
        truncated: false,
        approval_origin: None,
        external_send_warning: None,
    }
}

#[test]
fn decision_list_pagination_is_deterministic_and_sets_truncated_accurately() {
    let items = vec![
        decision_item("decision:t:c", "2026-12-01T10:00:00Z"),
        decision_item("decision:t:b", "2026-12-01T12:00:00Z"),
        decision_item("decision:t:a", "2026-12-01T12:00:00Z"),
        decision_item("decision:t:d", "2026-12-01T11:00:00Z"),
        decision_item("decision:t:e", "2026-12-01T09:00:00Z"),
    ];
    let mut seen = Vec::new();
    let mut cursor: Option<DecisionListCursor> = None;
    let mut pages = 0usize;
    loop {
        pages += 1;
        let (page, truncated, next_cursor) = paginate_decisions(items.clone(), 2, cursor.as_ref());
        seen.extend(page.into_iter().map(|i| i.id));
        if !truncated {
            assert!(next_cursor.is_none());
            break;
        }
        let raw = next_cursor.expect("truncated page must return nextCursor");
        cursor = Some(serde_json::from_str(&raw).unwrap());
    }
    assert_eq!(pages, 3);
    assert_eq!(
        seen,
        vec![
            "decision:t:a",
            "decision:t:b",
            "decision:t:d",
            "decision:t:c",
            "decision:t:e",
        ]
    );
}

#[tokio::test]
async fn inbox_merges_remote_peer_cards_with_machine_attribution_and_skips_unreachable_peers() {
    use goat2_contracts::{BotId, Epoch, MachineRef, NeedsYou, ParentRef};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // Append one local open Approval request on the default bot thread.
    let local_tid = host.bots_snapshot()[0].session_thread_id.clone();
    let mut local_req = opened("req-local-1", None, "it-1");
    local_req.item_id = None;
    local_req.summary = "Approve local deploy".into();
    local_req.opened_at = Some("2026-12-06T10:00:00Z".into());
    host.store()
        .append(&local_tid, vec![LogEvent::RequestOpened(local_req)])
        .unwrap();

    // Attach RemoteLinks with two remote peers: peer-a (reachable) and peer-b (offline).
    let links = crate::remote_links::RemoteLinks::new();
    host.inner.mesh.remote_links().set(links.clone()).ok();
    let hub = links.hub();

    let peer_a = MachineRef {
        node_id: "node-alpha".into(),
        name: "Alpha Box".into(),
    };
    let peer_b = MachineRef {
        node_id: "node-beta".into(),
        name: "Beta Box".into(),
    };

    let card_json =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");
    let make_remote_card = |id: &str, title: &str, seq: u64| -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(card_json).unwrap();
        c.id = ThreadId::new(id);
        c.title = title.into();
        c.card_seq = seq;
        c.updated_at = "2026-12-06T09:00:00Z".into();
        c.needs_you = None;
        c.needs_you_at = None;
        c.parent = None;
        c.bot_id = None;
        c
    };

    let mut feed_a = hub.attach(peer_a.clone()).unwrap();
    let mut parent_a = make_remote_card("thr-remote-parent", "Alpha Parent Bot", 1);
    parent_a.bot_id = Some(BotId::new("bot-alpha"));
    let mut worker_a = make_remote_card("thr-remote-worker", "Alpha Worker", 2);
    worker_a.parent = Some(ParentRef {
        thread_id: parent_a.id.clone(),
        by_item_id: goat2_contracts::ItemId::new("call-1"),
        wake_policy: Default::default(),
    });
    worker_a.needs_you = Some(NeedsYou {
        kind: RequestKind::Approval,
        summary: "Approve remote build".into(),
        request_id: None,
    });
    worker_a.needs_you_at = Some("2099-01-01T12:00:00Z".into());

    let mut decision_a = make_remote_card("thr-remote-dec", "Alpha Release", 3);
    decision_a.needs_you = Some(NeedsYou {
        kind: RequestKind::Decision,
        summary: "Pick rollout wave".into(),
        request_id: None,
    });
    decision_a.needs_you_at = Some("2099-01-01T11:00:00Z".into());

    let mut usage_a = make_remote_card("thr-remote-usage", "Alpha Quota", 4);
    usage_a.needs_you = Some(NeedsYou {
        kind: RequestKind::UsageLimit,
        summary: "Quota hit".into(),
        request_id: None,
    });
    usage_a.needs_you_at = Some("2020-01-01T09:30:00Z".into());

    let idle_a = make_remote_card("thr-remote-idle", "Alpha Idle", 5);

    feed_a.apply(|p| {
        let mut out = Vec::new();
        for c in [parent_a, worker_a, decision_a, usage_a, idle_a] {
            out.extend(p.changed(c));
        }
        out.extend(p.caught_up(Epoch::new("ep-a"), 5));
        (out, ())
    });

    let mut feed_b = hub.attach(peer_b.clone()).unwrap();
    let mut offline_b = make_remote_card("thr-beta-1", "Beta Task", 1);
    offline_b.needs_you = Some(NeedsYou {
        kind: RequestKind::Secret,
        summary: "Enter Beta token".into(),
        request_id: None,
    });
    offline_b.needs_you_at = Some("2099-01-01T13:00:00Z".into());
    feed_b.apply(|p| {
        let mut out = p.changed(offline_b);
        out.extend(p.caught_up(Epoch::new("ep-b"), 1));
        (out, ())
    });
    // Mark peer-b unreachable/disconnected: must degrade gracefully without breaking local or
    // peer-a items.
    feed_b.set_reachable(false);

    let read = inbox(&host).expect("inbox read succeeds with offline peer");
    // Expect 4 items ordered newest-first: worker_a (12:00), decision_a (11:00),
    // local (10:00), usage_a (09:30). Idle and offline peer-b excluded.
    assert_eq!(read.items.len(), 4, "{:#?}", read.items);
    assert_eq!(read.items[0].machine.as_ref(), Some(&peer_a));
    assert_eq!(read.items[0].title, "Approve remote build");
    assert_eq!(read.items[0].kind, Some(RequestKind::Approval));
    assert!(read.items[0].human_required);
    assert!(read.items[0].counted);
    assert_eq!(read.items[0].routed_to, Some(DecisionRoute::Person));
    assert_eq!(
        read.items[0].from.parent_thread_title.as_deref(),
        Some("Alpha Parent Bot")
    );
    assert_eq!(read.items[0].bot_id, Some(BotId::new("bot-alpha")));
    assert!(read.items[0].truncated);

    assert_eq!(read.items[1].machine.as_ref(), Some(&peer_a));
    assert_eq!(read.items[1].source, DecisionSource::Decision);
    assert!(!read.items[1].human_required);
    assert!(read.items[1].counted);

    assert_eq!(read.items[2].machine, None);
    assert_eq!(read.items[2].title, "Approve local deploy");

    assert_eq!(read.items[3].machine.as_ref(), Some(&peer_a));
    assert_eq!(read.items[3].kind, Some(RequestKind::UsageLimit));
    assert!(!read.items[3].counted);

    // Bringing peer-b back online surfaces its Secret request immediately.
    feed_b.set_reachable(true);
    let read_online = inbox(&host).unwrap();
    assert_eq!(read_online.items.len(), 5);
    assert_eq!(read_online.items[0].machine.as_ref(), Some(&peer_b));
    assert_eq!(read_online.items[0].kind, Some(RequestKind::Secret));
    assert!(read_online.items[0].human_required);

    // Dropping feed_b (peer left mesh) cleanly removes peer-b's items.
    drop(feed_b);
    let read_left = inbox(&host).unwrap();
    assert_eq!(read_left.items.len(), 4);
    assert!(
        read_left
            .items
            .iter()
            .all(|i| i.machine.as_ref() != Some(&peer_b))
    );

    host.shutdown().await;
}

#[tokio::test]
async fn open_request_with_inline_item_and_opened_at_skips_log_read() {
    use crate::store::{LaneAStore, ThreadStore};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ReadAfterCountingStore {
        inner: Arc<LaneAStore>,
        read_after_calls: AtomicUsize,
    }
    impl ThreadStore for ReadAfterCountingStore {
        fn index_epoch(&self) -> goat2_contracts::Epoch {
            self.inner.index_epoch()
        }
        fn create(
            &self,
            id: &ThreadId,
            created: goat2_contracts::ThreadCreated,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.create(id, created)
        }
        fn append(
            &self,
            id: &ThreadId,
            events: Vec<LogEvent>,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn card_and_fold(&self, id: &ThreadId) -> Option<(ThreadCard, goat2_contracts::Fold)> {
            self.inner.card_and_fold(id)
        }
        fn cards(&self) -> Vec<ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(
            &self,
            after: Option<&goat2_contracts::CardCursor>,
        ) -> crate::store::CardsAfter {
            self.inner.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&goat2_contracts::CardCursor>,
        ) -> (
            crate::store::CardsAfter,
            std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<goat2_contracts::Epoch> {
            self.inner.thread_epoch(id)
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.inner.last_seq(id)
        }
        fn read_after(
            &self,
            id: &ThreadId,
            after: u64,
        ) -> crate::store::StoreResult<Vec<goat2_contracts::LogLine>> {
            self.read_after_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.read_after(id, after)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool)> {
            self.inner.read_page(id, before, limit)
        }
        fn read_page_cursor(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool, Option<u64>)> {
            self.inner.read_page_cursor(id, before, limit)
        }
        fn read_page_sized(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<(goat2_contracts::LogLine, usize)>, bool, Option<u64>)>
        {
            self.inner.read_page_sized(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            blob: &goat2_contracts::BlobRef,
        ) -> crate::store::StoreResult<Vec<u8>> {
            self.inner.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> crate::store::StoreResult<()> {
            self.inner.flush()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (raw_store, _) = LaneAStore::open(dir.path()).unwrap();
    let counting = Arc::new(ReadAfterCountingStore {
        inner: Arc::new(raw_store),
        read_after_calls: AtomicUsize::new(0),
    });
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        counting.clone(),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let tid = ThreadId::new("thr_inline_req");
    let created: goat2_contracts::ThreadCreated = serde_json::from_value(json!({
        "kind": "user",
        "title": "Inline request",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test-model"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        },
        "followUpMode": "steer"
    }))
    .unwrap();
    counting.create(&tid, created).unwrap();
    let mut inline_item = crate::engine::fake::assistant_item(&tid, &"item-1".into(), "turn-1", "");
    inline_item.body = TurnItemBody::ApprovalRequest {
        request_id: RequestId::new("req-inline"),
        request_kind: goat2_contracts::ProviderRequestKind::Command,
        prompt: Some("Approve deploy?".into()),
        reason: None,
        options: None,
        exact: false,
    };
    let mut req = opened("req-inline", Some("run-1"), "item-1");
    req.opened_at = Some("2026-12-26T00:00:00Z".into());
    req.item = Some(Box::new(inline_item));
    counting
        .append(&tid, vec![LogEvent::RequestOpened(req)])
        .unwrap();

    let card = counting.card(&tid).unwrap();
    let items = items_of(&host, &card, None).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].context, "Approve deploy?");
    assert_eq!(
        counting.read_after_calls.load(Ordering::SeqCst),
        0,
        "inline r.item + opened_at must not trigger a full log read"
    );
}
