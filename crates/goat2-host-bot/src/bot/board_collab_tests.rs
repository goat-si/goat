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
            cursor,
            from: &bot(from),
            to: &bot(to),
            to_thread: &thread(to),
            delivery: &delivery,
            from_external: ext.0,
            to_external: ext.1,
            now_ms: self.now,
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
        cursor: None,
        from: Box::leak(Box::new(bot("a"))),
        to: Box::leak(Box::new(bot("b"))),
        to_thread: Box::leak(Box::new(thread("b"))),
        delivery,
        from_external: false,
        to_external: false,
        now_ms: 5,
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

/// An external conversation of a bot never hands internal work to the owner's bot; the owner's
/// bot may hand work out to it, its input is marked internal, and an unsent hand-off leaves no
/// hop and no mark behind.
#[tokio::test]
async fn an_external_conversation_cannot_hand_work_to_an_owner_bot() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let owner = host.bots_snapshot()[0].clone();
    let member = crate::bot::registry::create_bot(
        &host,
        "Scout".into(),
        "help".into(),
        owner.face.clone(),
        owner.default_model_selection.clone(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    let external = ThreadId::new(format!(
        "{}c1",
        goat2_contracts::TELEGRAM_CONVERSATION_THREAD_PREFIX
    ));
    host.store()
        .create(
            &external,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::Bot,
                bot_id: Some(member.bot_id.clone()),
                ..crate::test_store::created()
            },
        )
        .unwrap();
    assert!(crate::bot::capabilities::is_external_boundary(
        &host, &external
    ));
    let ext_run = RunId::new("run-ext");
    reply_sink::mark_run(&host, &ext_run, ExecutionOrigin::InternalBoard);
    let refused = prepare(
        &host,
        &external,
        &ext_run,
        &owner.session_thread_id,
        "k-ext",
        false,
    )
    .unwrap_err();
    assert_eq!(refused, Refusal::ExternalBoundary);
    assert_eq!(input_marks(dir.path()), 0, "nothing was marked");
    assert!(flows_of(&host, &member.bot_id, 10).is_empty());
    // A board delivery says so explicitly: refused the same way.
    assert_eq!(
        prepare(
            &host,
            &external,
            &RunId::new("any"),
            &owner.session_thread_id,
            "k-ext-2",
            true,
        )
        .unwrap_err(),
        Refusal::ExternalBoundary
    );

    // The owner's internal run hands work out to the external conversation.
    let owner_run = RunId::new("run-owner");
    reply_sink::mark_run(&host, &owner_run, ExecutionOrigin::InternalBoard);
    let hop = prepare(
        &host,
        &owner.session_thread_id,
        &owner_run,
        &external,
        "k-out",
        false,
    )
    .unwrap()
    .expect("a hand-off between two bots");
    assert_eq!(hop.hop, 1);
    assert_eq!(
        input_marks(dir.path()),
        1,
        "the input is marked before it is sent"
    );
    let stored = Ledger::load(&dir.path().join(FLOWS_FILE)).unwrap();
    assert_eq!(stored.flows.len(), 1);
    assert!(stored.flows[0].external);
    drop(hop);
    assert_eq!(
        input_marks(dir.path()),
        0,
        "an unsent hand-off keeps no mark"
    );
    assert!(
        Ledger::load(&dir.path().join(FLOWS_FILE))
            .unwrap()
            .flows
            .is_empty()
    );
    // A person's run (not internal, carrying no flow) sends as usual.
    assert!(
        prepare(
            &host,
            &owner.session_thread_id,
            &RunId::new("run-person"),
            &external,
            "k-person",
            false,
        )
        .unwrap()
        .is_none()
    );
    host.shutdown().await;
}
