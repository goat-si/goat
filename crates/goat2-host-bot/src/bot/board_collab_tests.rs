use super::*;

fn bot(name: &str) -> BotId {
    BotId::new(name)
}

fn thread(name: &str) -> ThreadId {
    ThreadId::new(format!("thr_{name}"))
}

/// A tiny world: each bot's current run stands at a cursor; `send` admits a hop, `deliver`
/// has the target's run take it (accept, then bind).
struct World {
    ledger: Ledger,
    now: i64,
    next: u32,
}

impl World {
    fn new() -> Self {
        Self {
            ledger: Ledger::default(),
            now: 1_000,
            next: 0,
        }
    }

    fn send_ext(
        &mut self,
        cursor: Option<&Cursor>,
        from: &str,
        to: &str,
        ext: (bool, bool),
    ) -> Result<(String, Admitted), Refusal> {
        self.next += 1;
        let delivery = format!("d{}", self.next);
        let admitted = self.ledger.admit(&HopRequest {
            machine: None,
            cursor,
            from: &bot(from),
            to: &bot(to),
            to_thread: &thread(to),
            delivery: &delivery,
            visibility: Visibility::Internal,
            from_run: None,
            from_thread: None,
            from_external: ext.0,
            to_external: ext.1,
            to_ordinary: false,
            now_ms: self.now,
            about: &About::default(),
            shown_in: None,
        })?;
        Ok((delivery, admitted))
    }

    fn send(
        &mut self,
        cursor: Option<&Cursor>,
        from: &str,
        to: &str,
    ) -> Result<(String, Admitted), Refusal> {
        self.send_ext(cursor, from, to, (false, false))
    }

    /// The target accepts the input and a run of it takes it: where that run stands.
    fn deliver(&mut self, to: &str, delivery: &str) -> Cursor {
        let input = InputId::new(format!("in_{delivery}"));
        assert!(self.ledger.accepted(&thread(to), delivery, &input));
        let (changed, cursor) = self.ledger.take(&[input]);
        assert!(changed);
        cursor.expect("the run carries the hop")
    }
}

fn root(flow: &Admitted) -> Cursor {
    Cursor {
        flow: flow.flow.clone(),
        hop: 0,
        parent: None,
    }
}

#[test]
fn hops_one_to_four_pass_and_the_fifth_stops_the_flow_for_good() {
    let mut w = World::new();
    let (d1, a1) = w.send(None, "a", "b").unwrap();
    assert_eq!(a1.hop, 1);
    let b = w.deliver("b", &d1);
    let (d2, a2) = w.send(Some(&b), "b", "a").unwrap();
    assert_eq!(a2.hop, 2);
    let a = w.deliver("a", &d2);
    let (d3, a3) = w.send(Some(&a), "a", "b").unwrap();
    assert_eq!(a3.hop, 3);
    let b = w.deliver("b", &d3);
    let (d4, a4) = w.send(Some(&b), "b", "a").unwrap();
    assert_eq!(a4.hop, MAX_AUTO_HOPS);
    let a = w.deliver("a", &d4);
    assert_eq!(
        w.send(Some(&a), "a", "b").unwrap_err(),
        Refusal::HopLimitExceeded { hop: 5, max: 4 }
    );
    assert!(w.ledger.flows[0].halted);
    // Stopped for good: even a hop from an earlier place in the flow is refused.
    let early = Cursor {
        flow: a1.flow.clone(),
        hop: 0,
        parent: None,
    };
    assert!(matches!(
        w.send(Some(&early), "a", "c"),
        Err(Refusal::HopLimitExceeded { .. })
    ));
    // A run that carries no flow (the person's new message) starts a new one at hop 1.
    let (_, fresh) = w.send(None, "a", "b").unwrap();
    assert_eq!(fresh.hop, 1);
    assert_ne!(fresh.flow, a1.flow);
}

#[test]
fn a_three_bot_ring_is_refused_and_answering_the_sender_is_not() {
    let mut w = World::new();
    let (d1, _) = w.send(None, "a", "b").unwrap();
    let b = w.deliver("b", &d1);
    let (d2, _) = w.send(Some(&b), "b", "c").unwrap();
    let c = w.deliver("c", &d2);
    assert_eq!(
        w.send(Some(&c), "c", "a").unwrap_err(),
        Refusal::RingDetected { to: bot("a") }
    );
    // C answers B, which sent it the work.
    let (_, answer) = w.send(Some(&c), "c", "b").unwrap();
    assert_eq!(answer.hop, 3);
}

#[test]
fn crossed_messages_are_refused_per_flow_and_unrelated_flows_pass() {
    let mut w = World::new();
    let (d1, f1) = w.send(None, "a", "b").unwrap();
    let a_root = root(&f1);
    let b = w.deliver("b", &d1);
    // B answers A while A's root run is still working.
    let (d2, _) = w.send(Some(&b), "b", "a").unwrap();
    // A sends B again before it took B's answer: the messages cross.
    assert_eq!(
        w.send(Some(&a_root), "a", "b").unwrap_err(),
        Refusal::Crossed { with: bot("b") }
    );
    // Another flow between the same bots is untouched: B's own new conversation reaches A.
    let (_, f2) = w.send(None, "b", "a").unwrap();
    assert_ne!(f2.flow, f1.flow);
    // And a third bot's flow too.
    assert!(w.send(None, "c", "a").is_ok());
    // Once A took B's answer it may answer it.
    let a = w.deliver("a", &d2);
    let (_, reply) = w.send(Some(&a), "a", "b").unwrap();
    assert_eq!(reply.hop, 3);
}

#[test]
fn an_external_boundary_never_reaches_an_owner_bot() {
    let mut w = World::new();
    // External to owner: refused.
    assert_eq!(
        w.send_ext(None, "ext", "owner", (true, false)).unwrap_err(),
        Refusal::ExternalBoundary
    );
    assert!(
        w.ledger.flows.is_empty(),
        "a refused first hop leaves no flow"
    );
    // Owner to external: passes and marks the flow external.
    let (d1, f) = w.send_ext(None, "owner", "ext", (false, true)).unwrap();
    assert!(w.ledger.flows.iter().any(|x| x.id == f.flow && x.external));
    let ext = w.deliver("ext", &d1);
    // The external bot cannot answer into the owner bot, nor hand work to another owner bot.
    assert_eq!(
        w.send_ext(Some(&ext), "ext", "owner", (true, false))
            .unwrap_err(),
        Refusal::ExternalBoundary
    );
    assert_eq!(
        w.send_ext(Some(&ext), "ext", "owner2", (true, false))
            .unwrap_err(),
        Refusal::ExternalBoundary
    );
    // Another external bot is fine.
    assert!(w.send_ext(Some(&ext), "ext", "ext2", (true, true)).is_ok());
}

#[test]
fn a_retry_keeps_its_hop_and_a_failed_send_leaves_nothing() {
    let mut w = World::new();
    let request = |delivery: &'static str| HopRequest {
        machine: None,
        cursor: None,
        from: Box::leak(Box::new(bot("a"))),
        to: Box::leak(Box::new(bot("b"))),
        to_thread: Box::leak(Box::new(thread("b"))),
        delivery,
        visibility: Visibility::Internal,
        from_run: None,
        from_thread: None,
        from_external: false,
        to_external: false,
        now_ms: 5,
        to_ordinary: false,
        shown_in: None,
        about: Box::leak(Box::default()),
    };
    let first = w.ledger.admit(&request("k")).unwrap();
    let again = w
        .ledger
        .admit(&HopRequest {
            cursor: Some(&root(&first)),
            ..request("k")
        })
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(w.ledger.flows[0].hops.len(), 1);
    assert!(w.ledger.revoke(&first.flow, "k"));
    assert!(w.ledger.flows.is_empty());
}

#[test]
fn flows_age_out_are_bounded_and_survive_a_save() {
    let mut w = World::new();
    for n in 0..(FLOWS_MAX + 10) {
        w.now = n as i64;
        w.send(None, "a", "b").unwrap();
    }
    assert_eq!(w.ledger.flows.len(), FLOWS_MAX);
    assert!(w.ledger.flows.iter().all(|f| f.updated_at_ms >= 10));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FLOWS_FILE);
    w.ledger.save(&path).unwrap();
    assert_eq!(Ledger::load(&path).unwrap(), w.ledger);
    w.ledger.prune(FLOWS_MAX as i64 + 10 + FLOW_TTL_MS);
    assert!(w.ledger.flows.is_empty());
    assert_eq!(
        Ledger::load(&dir.path().join("missing.json")).unwrap(),
        Ledger::default()
    );
}
#[test]
fn a_board_root_counts_from_zero_and_a_lost_flow_never_restarts() {
    let mut w = World::new();
    let root = w.ledger.open_board(
        &bot("a"),
        &thread("a"),
        "root",
        BoardStart::default(),
        w.now,
    );
    assert_eq!(root.hop, 0);
    let a = w.deliver("a", "root");
    assert_eq!(a.hop, 0);
    let (d1, h1) = w.send(Some(&a), "a", "b").unwrap();
    assert_eq!(h1.hop, 1);
    let b = w.deliver("b", &d1);
    let (d2, _) = w.send(Some(&b), "b", "c").unwrap();
    let c = w.deliver("c", &d2);
    assert_eq!(
        w.send(Some(&c), "c", "a").unwrap_err(),
        Refusal::RingDetected { to: bot("a") }
    );
    // The flow ages out: the run that carried it gets no fresh count.
    w.ledger.prune(w.now + FLOW_TTL_MS);
    assert_eq!(
        w.send(Some(&c), "c", "b").unwrap_err(),
        Refusal::FlowUnknown
    );
    assert!(w.ledger.flows.is_empty(), "nothing was recorded");
}

async fn host_at(dir: &std::path::Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

fn input_marks(dir: &std::path::Path) -> usize {
    goat2_host_ports::bot::reply_sink::InputMarks::load(
        &dir.join(goat2_host_ports::bot::reply_sink::MARKS_FILE),
    )
    .unwrap()
    .marks
    .len()
}

/// Host side: a board delivery to a bot's external conversation opens a flow there whose runs
/// never reach the owner's bot; internal work never moves into another conversation of its own
/// bot; an internal run with no known flow hands nothing on; an unsent hand-off keeps nothing.
#[tokio::test]
async fn hand_offs_fence_the_boundary_unknown_flows_and_own_conversations() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let owner = host.bots_snapshot()[0].clone();
    let member = member_bot(&host, &owner);
    let external = external_conversation(&host, &member);
    assert!(crate::bot::capabilities::is_external_boundary(
        &host, &external
    ));

    // A board delivery to the external conversation: hop 0, marked before it is sent.
    let root = open_root(&host, &external, "root-ext")
        .unwrap()
        .expect("a bot's conversation");
    assert_eq!(input_marks(dir.path()), 1);
    root.sent(&InputId::new("in_root_ext"));
    let ext_run = RunId::new("run-ext");
    bound(&host, &ext_run, &[InputId::new("in_root_ext")]);
    reply_sink::mark_run(&host, &ext_run, ExecutionOrigin::InternalBoard);
    assert_eq!(run_cursor(&host, &ext_run).map(|c| c.hop), Some(0));
    let ext_to_owner = |key: &str, run: &RunId, board: bool| {
        prepare(&host, &external, run, &owner.session_thread_id, key, board)
    };
    assert_eq!(
        ext_to_owner("k-ext", &ext_run, false).unwrap_err(),
        Refusal::ExternalBoundary
    );
    // Board work from a person's run there is fenced the same way.
    let input = InputId::new("in_run-person-ext");
    let root = Some(Cursor::root(&input));
    origin::place(&host, &external, &input, root);
    bound(&host, &RunId::new("run-person-ext"), &[input]);
    assert_eq!(
        ext_to_owner("k-ext-2", &RunId::new("run-person-ext"), true).unwrap_err(),
        Refusal::ExternalBoundary
    );
    // Internal work never moves into another conversation of its own bot.
    assert_eq!(
        prepare(
            &host,
            &external,
            &ext_run,
            &member.session_thread_id,
            "k-own",
            false
        )
        .unwrap_err(),
        Refusal::OwnConversation
    );
    // An internal run that carries no flow the host knows hands nothing on.
    let lost = RunId::new("run-lost");
    reply_sink::mark_run(&host, &lost, ExecutionOrigin::InternalBoard);
    assert_eq!(
        prepare(
            &host,
            &owner.session_thread_id,
            &lost,
            &member.session_thread_id,
            "k-lost",
            false
        )
        .unwrap_err(),
        Refusal::FlowUnknown
    );
    assert_eq!(input_marks(dir.path()), 1, "no refusal marked anything");

    let input = InputId::new("in_run-owner");
    let root = Some(Cursor::root(&input));
    origin::place(&host, &owner.session_thread_id, &input, root);
    bound(&host, &RunId::new("run-owner"), &[input]);
    // The owner's person run hands work out as board work: hop 1 of a new flow, marked before
    // it is sent; unsent, nothing stays.
    let hop = prepare(
        &host,
        &owner.session_thread_id,
        &RunId::new("run-owner"),
        &external,
        "k-out",
        true,
    )
    .unwrap()
    .expect("a hand-off between two bots");
    assert_eq!(hop.hop, 1);
    assert_eq!(input_marks(dir.path()), 2);
    drop(hop);
    assert_eq!(
        input_marks(dir.path()),
        1,
        "an unsent hand-off keeps no mark"
    );
    let stored = Ledger::load(&dir.path().join(FLOWS_FILE)).unwrap();
    assert!(
        stored
            .flows
            .iter()
            .flat_map(|f| f.hops.iter())
            .all(|h| h.delivery != "k-out")
    );
    // A run the host cannot trace hands nothing on.
    let untraced = RunId::new("run-untraced");
    let owner_to_member = |run: &RunId| {
        let (from, to) = (&owner.session_thread_id, &member.session_thread_id);
        prepare(&host, from, run, to, "k-untraced", false)
    };
    assert_eq!(
        owner_to_member(&untraced).unwrap_err().code(),
        "unknown_origin"
    );
    let input = InputId::new("in_run-person");
    let root = Some(Cursor::root(&input));
    origin::place(&host, &owner.session_thread_id, &input, root);
    bound(&host, &RunId::new("run-person"), &[input]);
    // A person's run that is not board work starts a conversation: counted from hop 1 and never marked internal.
    let hop = prepare(
        &host,
        &owner.session_thread_id,
        &RunId::new("run-person"),
        &external,
        "k-person",
        false,
    )
    .unwrap()
    .expect("a hand-off between two bots");
    assert_eq!(hop.hop, 1);
    assert_eq!(input_marks(dir.path()), 1, "a conversation is not hidden");
    drop(hop);
    let stored = Ledger::load(&dir.path().join(FLOWS_FILE)).unwrap();
    let sent = |key: &str| (stored.flows.iter().flat_map(|f| &f.hops)).any(|h| h.delivery == key);
    assert!(!sent("k-person"), "an unsent hand-off leaves nothing");
    // The boundary holds in a conversation too, under the reason its card shows.
    let refused = ext_to_owner("k-ext-3", &RunId::new("run-person-ext"), false).unwrap_err();
    assert_eq!(refused.code(), "external_boundary");
    host.shutdown().await;
}

/// Stored flows that cannot be read stay as they are and no hand-off passes; a hand-off stored
/// before a stop whose input never arrived is taken back at start, with its mark.
#[tokio::test]
async fn an_unreadable_ledger_fails_closed_and_unsent_hops_are_taken_back_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let owner = host.bots_snapshot()[0].clone();
    let member = member_bot(&host, &owner);
    // Stored, then the host stops before the send: the files as they were at that moment come
    // back after the stop.
    let root = open_root(&host, &member.session_thread_id, "root-lost")
        .unwrap()
        .expect("a bot's conversation");
    assert_eq!(input_marks(dir.path()), 1);
    let files = [FLOWS_FILE, goat2_host_ports::bot::reply_sink::MARKS_FILE].map(|name| {
        (
            dir.path().join(name),
            std::fs::read(dir.path().join(name)).unwrap(),
        )
    });
    drop(root);
    host.shutdown().await;
    drop(host);
    for (path, bytes) in &files {
        std::fs::write(path, bytes).unwrap();
    }
    assert_eq!(input_marks(dir.path()), 1);
    let host = host_at(dir.path()).await;
    assert!(
        Ledger::load(&dir.path().join(FLOWS_FILE))
            .unwrap()
            .flows
            .is_empty(),
        "the unsent hop was taken back"
    );
    assert_eq!(input_marks(dir.path()), 0, "and its mark");
    host.shutdown().await;
    drop(host);

    std::fs::write(dir.path().join(FLOWS_FILE), b"{not json").unwrap();
    let host = host_at(dir.path()).await;
    let refused = prepare(
        &host,
        &owner.session_thread_id,
        &RunId::new("run-owner"),
        &member.session_thread_id,
        "k-1",
        true,
    )
    .unwrap_err();
    assert!(matches!(refused, Refusal::Unavailable(_)), "{refused:?}");
    assert!(matches!(
        open_root(&host, &member.session_thread_id, "root-2"),
        Err(Refusal::Unavailable(_))
    ));
    assert_eq!(
        std::fs::read(dir.path().join(FLOWS_FILE)).unwrap(),
        b"{not json",
        "the unreadable file is kept as it is"
    );
    assert_eq!(input_marks(dir.path()), 0, "nothing was marked");
    host.shutdown().await;
}

fn member_bot(host: &Host, owner: &goat2_contracts::BotProfile) -> goat2_contracts::BotProfile {
    crate::bot::registry::create_bot(
        host,
        "Scout".into(),
        "help".into(),
        owner.face.clone(),
        owner.default_model_selection.clone(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap()
}

/// A Telegram conversation of `bot` (an external boundary).
fn external_conversation(host: &Host, bot: &goat2_contracts::BotProfile) -> ThreadId {
    let id = ThreadId::new(format!(
        "{}c1",
        goat2_contracts::TELEGRAM_CONVERSATION_THREAD_PREFIX
    ));
    host.store()
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::Bot,
                bot_id: Some(bot.bot_id.clone()),
                ..crate::test_store::created()
            },
        )
        .unwrap();
    id
}

/// Belonging to a flow and being hidden are two things: only a run that takes work of an internal flow is hidden.
/// A stored flow without the field is from before it and stays internal.
#[tokio::test]
async fn only_an_internal_flow_hides_the_run_that_takes_its_work() {
    let dir = tempfile::tempdir().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let flow = |id: &str, visibility: Option<&str>| {
        let mut flow = serde_json::json!({
            "id": format!("flow_{id}"), "origin": "a", "updatedAtMs": now,
            "hops": [{ "delivery": id, "from": "a", "to": "b", "toThread": "thr_b", "hop": 1, "input": format!("in_{id}") }],
        });
        if let Some(visibility) = visibility {
            flow["visibility"] = visibility.into();
        }
        flow
    };
    let stored = serde_json::json!({ "flows": [
        flow("old", None),
        flow("board", Some("internal")),
        flow("chat", Some("conversation")),
    ] });
    std::fs::write(dir.path().join(FLOWS_FILE), stored.to_string()).unwrap();
    let host = host_at(dir.path()).await;
    let sink_after = |id: &str| {
        let run = RunId::new(format!("run_{id}"));
        bound(&host, &run, &[InputId::new(format!("in_{id}"))]);
        assert_eq!(
            run_cursor(&host, &run).map(|c| c.hop),
            Some(1),
            "{id} is counted"
        );
        reply_sink::run_sink(&host, &run)
    };
    assert_eq!(sink_after("old"), ReplySink::InternalBoard);
    assert_eq!(sink_after("board"), ReplySink::InternalBoard);
    assert_eq!(sink_after("chat"), ReplySink::UserChat);
    host.shutdown().await;
}

/// A run that takes board work and a bot's message is hidden, and stands at the higher of the two hops.
#[test]
fn a_run_with_both_kinds_of_work_is_internal_at_the_higher_hop() {
    let hop = |id: &str, hop: u32| Hop {
        result: None,
        delivery: id.into(),
        from: bot("a"),
        to: bot("b"),
        to_thread: thread("b"),
        hop,
        parent: None,
        input: Some(InputId::new(format!("in_{id}"))),
        taken: false,
        carried: false,
        from_run: None,
        taken_by: None,
        from_thread: None,
        sent_at_ms: 0,
        answers: false,
        ret: Return::Open,
        to_ordinary: false,
        about: About::default(),
        answered: None,
        settled_at_ms: None,
        machine: None,
        asker: None,
    };
    let flow = |id: &str, visibility: Visibility, at: u32| Flow {
        launched_on: Vec::new(),
        id: format!("flow_{id}"),
        origin: bot("a"),
        visibility,
        continues: None,
        external: false,
        halted: false,
        linked: 0,
        sealed: false,
        hops: vec![hop(id, at)],
        updated_at_ms: 1,
        extra_hops: 0,
        refused: Vec::new(),
        peer: None,
        unconfirmed: Vec::new(),
        over_at_ms: None,
        shown: Shown::default(),
        shown_in: None,
        stopped_at_ms: None,
    };
    let mut ledger = Ledger {
        flows: vec![
            flow("board", Visibility::Internal, 1),
            flow("chat", Visibility::Conversation, 3),
        ],
        ..Ledger::default()
    };
    let (_, at) = ledger.take(&[InputId::new("in_board"), InputId::new("in_chat")]);
    let at = at.unwrap();
    assert_eq!((at.flow.as_str(), at.hop), ("flow_board", 3));
    assert_eq!(at.parent.as_deref(), Some("board"));
}

/// A bot in a visible conversation posts on a board: that work stays hidden, and it goes on with the conversation's
/// count, so a board is no way around the limit.
#[test]
fn board_work_from_a_conversation_is_internal_and_goes_on_counting() {
    let mut w = World::new();
    let mut hand_off = |at: Option<&Cursor>, key: &str, visibility: Visibility| {
        w.ledger.admit(&HopRequest {
            machine: None,
            cursor: at,
            from: &bot("a"),
            to: &bot("b"),
            to_thread: &thread("b"),
            delivery: key,
            visibility,
            from_run: None,
            from_thread: None,
            from_external: false,
            to_external: false,
            to_ordinary: false,
            now_ms: 1_000,
            about: &About::default(),
            shown_in: None,
        })
    };
    let chat = hand_off(None, "chat", Visibility::Conversation).unwrap();
    let at = |hop: u32| Cursor {
        flow: chat.flow.clone(),
        hop,
        parent: None,
    };
    let board = hand_off(Some(&at(2)), "board", Visibility::Internal).unwrap();
    let past = hand_off(Some(&at(4)), "past", Visibility::Internal);
    assert_eq!(board.hop, 3, "the count goes on");
    assert_ne!(
        board.flow, chat.flow,
        "a conversation never holds board work"
    );
    assert!(w.ledger.is_internal(&board.flow));
    assert!(!w.ledger.is_internal(&chat.flow));
    let continues = |id: &str| {
        w.ledger
            .flows
            .iter()
            .find(|f| f.id == id)
            .unwrap()
            .continues
            .clone()
    };
    assert_eq!(continues(&board.flow), Some(chat.flow.clone()));
    assert_eq!(
        past.unwrap_err(),
        Refusal::HopLimitExceeded { hop: 5, max: 4 }
    );
}

/// One message of a person pays for 64 hand-offs in all, board work included, however short each chain is.
#[test]
fn everything_a_person_started_shares_one_budget() {
    let mut w = World::new();
    let start = Cursor::root(&InputId::new("in_person"));
    let mut send = |at: &Cursor, visibility: Visibility| {
        w.next += 1;
        let delivery = format!("d{}", w.next);
        w.ledger.admit(&HopRequest {
            machine: None,
            cursor: Some(at),
            from: &bot("a"),
            to: &bot("b"),
            to_thread: &thread("b"),
            delivery: &delivery,
            visibility,
            from_run: None,
            from_thread: None,
            from_external: false,
            to_external: false,
            to_ordinary: false,
            now_ms: w.now,
            about: &About::default(),
            shown_in: None,
        })
    };
    for n in 0..FLOW_HOPS_MAX {
        let visibility = match n % 2 {
            0 => Visibility::Conversation,
            _ => Visibility::Internal,
        };
        assert_eq!(send(&start, visibility).unwrap().hop, 1, "hand-off {n}");
    }
    for visibility in [Visibility::Conversation, Visibility::Internal] {
        assert_eq!(
            send(&start, visibility).unwrap_err(),
            Refusal::RequestLimit { max: FLOW_HOPS_MAX }
        );
    }
    // Another message of the person is another exchange.
    let next = Cursor::root(&InputId::new("in_person_2"));
    assert_eq!(send(&next, Visibility::Conversation).unwrap().hop, 1);
}

/// A hand-off that was not sent gives its part of the budget back and leaves no empty exchange.
#[test]
fn unsent_board_work_leaves_no_exchange_behind() {
    let mut w = World::new();
    let start = Cursor::root(&InputId::new("in_person"));
    let (delivery, admitted) = w.send(Some(&start), "a", "b").unwrap();
    assert_eq!(
        w.ledger.flows.len(),
        2,
        "the conversation and its board work"
    );
    assert!(w.ledger.revoke(&admitted.flow, &delivery));
    assert!(w.ledger.flows.is_empty(), "{:?}", w.ledger.flows);
}

/// Queued work of one kind shares a run, and a person's message goes with either. The other kind waits.
#[tokio::test]
async fn hidden_and_visible_work_never_share_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let owner = host.bots_snapshot()[0].session_thread_id.clone();
    let (hidden, visible, person) = (
        InputId::new("in_hidden"),
        InputId::new("in_visible"),
        InputId::new("in_person"),
    );
    (open_root(&host, &owner, "post").unwrap().unwrap()).sent(&hidden);
    origin::place(&host, &owner, &visible, Some(Cursor::root(&person)));
    let len = |inputs: [&InputId; 3]| batch_len(&host, &inputs.map(Clone::clone));
    assert_eq!(len([&hidden, &person, &visible]), 2);
    assert_eq!(len([&person, &visible, &hidden]), 2);
    assert_eq!(len([&person, &visible, &visible]), 3);

    let (seen, board) = (RunId::new("run-seen"), RunId::new("run-board"));
    bound(&host, &seen, std::slice::from_ref(&visible));
    bound(&host, &board, std::slice::from_ref(&hidden));
    assert!(!may_join(&host, &seen, &hidden));
    assert!(!may_join(&host, &board, &visible));
    assert!(may_join(&host, &seen, &visible) && may_join(&host, &board, &hidden));
    assert!(may_join(&host, &seen, &person) && may_join(&host, &board, &person));
    host.shutdown().await;
}

/// An older GOAT takes every flow for hidden work, so visible ones are in a file it does not know.
#[test]
fn the_flows_of_an_older_version_are_taken_over_and_its_file_stays_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join(OLD_FLOWS_FILE);
    let flows = r#"{"flows":[{"id":"f1","origin":"a","hops":[],"updatedAtMs":1}]}"#;
    std::fs::write(&old, flows).unwrap();
    let path = dir.path().join(FLOWS_FILE);
    let mut ledger = Ledger::load(&path).unwrap();
    assert_eq!(ledger.flows.len(), 1);
    assert!(ledger.flows[0].visibility.is_internal());
    ledger.flows.clear();
    ledger.save(&path).unwrap();
    assert!(Ledger::load(&path).unwrap().flows.is_empty());
    assert_eq!(std::fs::read_to_string(&old).unwrap(), flows);
}
