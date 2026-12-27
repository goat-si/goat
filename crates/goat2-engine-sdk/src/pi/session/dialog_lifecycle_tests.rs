use super::*;
use super::{
    engine::wait_steer,
    factory::{collect_pi_skill_args, is_plan_engine_config},
};

#[tokio::test]
async fn failed_settlement_probe_retries_then_finishes() {
    let (session, mut outbound) = test_session();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({"type":"agent_settled"})))
        .unwrap();
    let Inbound::Record(first) = outbound.recv().await.unwrap() else {
        panic!("expected probe")
    };
    tokio::time::pause();
    let (barrier_tx, barrier_rx) = oneshot::channel();
    session
        .shared
        .lock()
        .await
        .barriers
        .insert("sync".into(), barrier_tx);
    in_tx
        .send(Inbound::Record(
            json!({"type":"response","id":first["id"],"success":false,"error":"unavailable"}),
        ))
        .unwrap();
    in_tx
        .send(Inbound::Record(
            json!({"type":"response","id":"sync","success":true,"data":{"isStreaming":false}}),
        ))
        .unwrap();
    barrier_rx.await.unwrap();
    tokio::time::advance(PROBE_RETRY_DELAY).await;
    tokio::time::resume();
    let Inbound::Record(retry) = tokio::time::timeout(Duration::from_secs(3), outbound.recv())
        .await
        .expect("retry required")
        .unwrap()
    else {
        panic!("expected retry")
    };
    assert_eq!(retry["type"], "get_state");
    in_tx.send(Inbound::Record(json!({"type":"response","id":retry["id"],"success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":0}}))).unwrap();
    loop {
        match events.recv().await.expect("event") {
            EngineEvent::TurnFinished { .. } => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn settlement_probe_exhaustion_exits_and_terminates_process() {
    let (session, mut outbound) = test_session();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({"type":"agent_settled"})))
        .unwrap();
    for attempt in 0..3 {
        let Inbound::Record(probe) = outbound.recv().await.unwrap() else {
            panic!("expected probe {attempt}")
        };
        tokio::time::pause();
        let (barrier_tx, barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("sync".into(), barrier_tx);
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":probe["id"],"success":false}),
            ))
            .unwrap();
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"sync","success":true,"data":{"isStreaming":false}}),
            ))
            .unwrap();
        barrier_rx.await.unwrap();
        tokio::time::advance(PROBE_RETRY_DELAY).await;
        tokio::time::resume();
    }
    assert!(
        matches!(events.recv().await, Some(EngineEvent::Exited { reason }) if reason.contains("settlement state check failed"))
    );
    assert!(matches!(outbound.recv().await, Some(Inbound::Closed(_))));
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn lost_settlement_probe_retries_after_timeout() {
    let (session, mut outbound) = test_session();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({"type":"agent_settled"})))
        .unwrap();
    let Inbound::Record(first) = outbound.recv().await.unwrap() else {
        panic!("expected probe")
    };
    tokio::time::pause();
    tokio::time::advance(PROBE_TIMEOUT).await;
    tokio::time::advance(PROBE_RETRY_DELAY).await;
    tokio::time::resume();
    let Inbound::Record(retry) = outbound.recv().await.unwrap() else {
        panic!("expected retry")
    };
    assert_ne!(first["id"], retry["id"]);
    in_tx.send(Inbound::Record(json!({"type":"response","id":retry["id"],"success":true,"data":{"isStreaming":false,"isCompacting":false}}))).unwrap();
    loop {
        match events.recv().await.expect("event") {
            EngineEvent::TurnFinished { .. } => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn settlement_probe_send_failure_is_visible() {
    let (session, _) = test_session();
    session.client.conn.close_input().await;
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({"type":"agent_settled"})))
        .unwrap();
    assert!(
        matches!(events.recv().await, Some(EngineEvent::Exited { reason }) if reason.contains("settlement state check failed"))
    );
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn admission_barrier_rejects_pending_messages() {
    let (session, _) = test_session();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, _) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    let (barrier_tx, barrier_rx) = oneshot::channel();
    session
        .shared
        .lock()
        .await
        .barriers
        .insert("barrier".into(), barrier_tx);
    in_tx.send(Inbound::Record(json!({"type":"response","id":"barrier","success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":1}}))).unwrap();
    assert!(!barrier_rx.await.unwrap().idle);
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn busy_probe_waits_and_new_activity_invalidates_retry() {
    for activity in [false, true] {
        let (session, mut outbound) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, _) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        in_tx
            .send(Inbound::Record(json!({"type":"agent_settled"})))
            .unwrap();
        let Inbound::Record(probe) = outbound.recv().await.unwrap() else {
            panic!("expected probe")
        };
        tokio::time::pause();
        let (barrier_tx, barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("sync".into(), barrier_tx);
        in_tx.send(Inbound::Record(if activity {
                json!({"type":"response","id":probe["id"],"success":false})
            } else {
                json!({"type":"response","id":probe["id"],"success":true,"data":{"isStreaming":true}})
            })).unwrap();
        if activity {
            in_tx
                .send(Inbound::Record(json!({"type":"agent_start"})))
                .unwrap();
        }
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"sync","success":true,"data":{"isStreaming":false}}),
            ))
            .unwrap();
        barrier_rx.await.unwrap();
        tokio::time::advance(Duration::from_secs(10)).await;
        assert!(session.shared.lock().await.idle_probe.is_none());
        assert!(outbound.try_recv().is_err());
        tokio::time::resume();
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }
}

fn test_session_translator() -> Translator {
    Translator::new(
        ThreadId::from("test"),
        "session".into(),
        "mhc",
        "mhc".into(),
    )
}

fn mhc_permission_request(title: &str) -> UiRequest {
    UiRequest {
        runless: false,
        method: "select".into(),
        form: test_session_translator()
            .permission_prompt(&json!({"method":"select","title":title,"options":["Allow once","Allow always","Deny","Deny with feedback"]}))
            .map(|prompt| Form::Permission(Box::new(prompt))),
        approval_key: (title.to_owned(), String::new()),
        token: "token".into(),
        deadline: None,
        expiry: None,
        route: None,
    }
}

#[tokio::test]
async fn mhc_permission_decisions_answer_with_mhc_option_text() {
    let (session, mut outbound) = test_session();
    for (key, outcome, expected) in [
        (
            "once",
            RequestOutcome::Accept,
            json!({"value":"Allow once"}),
        ),
        (
            "session",
            RequestOutcome::AcceptForSession,
            json!({"value":"Allow once"}),
        ),
        ("deny", RequestOutcome::Decline, json!({"value":"Deny"})),
        ("cancel", RequestOutcome::Cancel, json!({"cancelled":true})),
    ] {
        let title = format!("Permission required: edit\n\nFile: {key}.txt");
        session
            .shared
            .lock()
            .await
            .requests
            .insert(key.into(), mhc_permission_request(&title));
        session
            .answer_request(
                key,
                RequestAnswer {
                    outcome,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        let Inbound::Record(response) = outbound.recv().await.unwrap() else {
            panic!("expected response for {key}")
        };
        let mut want = json!({"type":"extension_ui_response","id":key});
        want.as_object_mut()
            .unwrap()
            .extend(expected.as_object().unwrap().clone());
        assert_eq!(response, want, "{key}");
    }
    let state = session.shared.lock().await;
    let cached = |key: &str| {
        state.approvals.contains(&(
            format!("Permission required: edit\n\nFile: {key}.txt"),
            String::new(),
        ))
    };
    assert!(
        cached("session"),
        "accept for session is remembered by GOAT"
    );
    assert!(!cached("once") && !cached("deny") && !cached("cancel"));
    assert!(state.requests.is_empty());
    drop(state);
    session.shutdown().await;
}

#[test]
fn mhc_goat_call_and_screen_permissions_are_never_session_cached() {
    for title in [
        "Permission required: mcp_goat_goat_call\n\nPatterns:\n  - thread.rename",
        "Permission required: mcp_goat_goat_screen_run\n\nTool: goat_screen_run",
    ] {
        assert!(is_non_cacheable_approval(title, ""), "{title:?}");
    }
    // A prompt that names no operation (`Patterns: *`, e.g. `eval`) would approve every later call.
    assert!(is_non_cacheable_approval(
        "Permission required: eval\n\nTool: eval\n\nPatterns:\n  - *",
        ""
    ));
    for title in [
        "Permission required: edit\n\nFile: a.txt",
        "Permission required: edit\n\nFile: a.txt\n\nPatterns:\n  - a.txt",
        "Permission required: read\n\nPath: *\n\nPatterns:\n  - *\n  - b",
        "Permission required: bash\n\nCommand: $ ls *\n\nPatterns:\n  - ls *",
    ] {
        assert!(!is_non_cacheable_approval(title, ""), "{title:?}");
    }
}

/// The live path: pump recognizes the select, opens an approval and stores the request as a
/// permission, so `answer_request` replies with mhc's option text and fills the session cache.
#[tokio::test]
async fn mhc_permission_select_through_pump_is_an_approval_answered_allow_once() {
    let (session, mut outbound) = test_session();
    session.shared.lock().await.translator = Translator::new(
        ThreadId::from("test"),
        "engine".into(),
        "mhc",
        "test".into(),
    );
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    let title =
        |file: &str| format!("Permission required: edit\n\nFile: {file}\n\nPatterns:\n  - {file}");
    for (key, outcome, cached) in [
        ("once", RequestOutcome::Accept, false),
        ("session", RequestOutcome::AcceptForSession, true),
    ] {
        in_tx
            .send(Inbound::Record(json!({
                "type":"extension_ui_request","id":key,"method":"select","title":title(key),
                "options":["Allow once","Allow always","Deny","Deny with feedback"]
            })))
            .unwrap();
        pumped(&session, &in_tx).await;
        let opened = std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
            EngineEvent::RequestOpened { key: k, kind, .. } if k == key => Some(kind),
            _ => None,
        });
        assert_eq!(
            opened,
            Some(goat2_contracts::RequestKind::Approval),
            "{key}"
        );
        session
            .answer_request(
                key,
                RequestAnswer {
                    outcome,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        let Inbound::Record(response) = outbound.recv().await.unwrap() else {
            panic!("expected response for {key}")
        };
        assert_eq!(
            response,
            json!({"type":"extension_ui_response","id":key,"value":"Allow once"}),
            "{key}"
        );
        assert_eq!(
            session
                .shared
                .lock()
                .await
                .approvals
                .contains(&(title(key), String::new())),
            cached,
            "{key}"
        );
    }
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn cached_mhc_permission_is_answered_allow_once_without_a_request() {
    let (session, mut outbound) = test_session();
    let title = "Permission required: edit\n\nFile: a.txt";
    {
        let mut state = session.shared.lock().await;
        state.translator = Translator::new(
            ThreadId::from("test"),
            "engine".into(),
            "mhc",
            "test".into(),
        );
        state.approvals.insert((title.to_owned(), String::new()));
    }
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({
            "type":"extension_ui_request","id":"cached","method":"select","title":title,
            "options":["Allow once","Allow always","Deny","Deny with feedback"]
        })))
        .unwrap();
    pumped(&session, &in_tx).await;
    let Inbound::Record(response) = outbound.recv().await.unwrap() else {
        panic!("expected response")
    };
    assert_eq!(
        response,
        json!({"type":"extension_ui_response","id":"cached","value":"Allow once"})
    );
    assert!(!session.shared.lock().await.requests.contains_key("cached"));
    drop(in_tx);
    task.await.unwrap();
    assert!(
        !std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, EngineEvent::RequestOpened { .. })),
        "a cached approval opens no request"
    );
    session.shutdown().await;
}

pub(super) fn test_session() -> (PiSession, mpsc::UnboundedReceiver<Inbound>) {
    let (session, outbound, _) = test_session_with_events();
    (session, outbound)
}

fn test_session_with_events() -> (
    PiSession,
    mpsc::UnboundedReceiver<Inbound>,
    mpsc::UnboundedReceiver<EngineEvent>,
) {
    test_session_with_launch(echo_pi())
}

// Run the fixtures directly through Node on PATH, as the SDK helper tests do.
fn fake_pi(script: &str) -> Launch {
    Launch::new("node")
        .arg("--eval")
        .arg(script)
        .without_host_identity()
}

fn echo_pi() -> Launch {
    fake_pi("process.stdin.pipe(process.stdout);")
}

fn test_session_with_launch(
    launch: Launch,
) -> (
    PiSession,
    mpsc::UnboundedReceiver<Inbound>,
    mpsc::UnboundedReceiver<EngineEvent>,
) {
    let (child, client, outbound) = spawn(&launch).unwrap();
    let pgid = child.pid();
    let child = Arc::new(Mutex::new(child));
    let mut translator =
        Translator::new(ThreadId::from("test"), "engine".into(), "pi", "test".into());
    translator.translate(
        &json!({"type":"extension_ui_request","id":"request","method":"select","title":"Pick"}),
        "turn",
    );
    let flags = SessionFlags::default();
    let state = Shared {
        session_file: "/tmp/test".into(),
        turn: Some("turn".into()),
        last_turn: None,
        unowned: false,
        wake: None,
        requests: HashMap::new(),
        approvals: HashSet::new(),
        custom: CustomAnswers::default(),
        pending_prompts: HashMap::new(),
        steer_inputs: HashMap::new(),
        unread_steers: VecDeque::new(),
        idle_probe: None,
        probe_attempt: 0,
        exited: false,
        process: child.clone(),
        settled: None,
        saw_activity: true,
        agent_running: true,
        command_candidate: false,
        start_user_pending: false,
        compacting: false,
        deferred_failure: None,
        abort_pending: false,
        abort_generation: 0,
        barriers: HashMap::new(),
        goat_gate: false,
        approved_calls: HashSet::new(),
        denied: HashSet::new(),
        background_items: 0,
        owed: OwedWork::default(),
        flags: flags.clone(),
        translator,
    };
    let (events, events_rx) = mpsc::unbounded_channel();
    (
        PiSession {
            client,
            process: child,
            pgid,
            shared: Arc::new(StateLock::new(state)),
            events,
            next_turn: AtomicU64::new(1),
            turn_prefix: "test".into(),
            runtime_mode: RuntimeMode::FullAccess,
            interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
            flags,
            forced: Default::default(),
            unanswered_reads: AtomicU64::new(0),
            told_dropped_work: Default::default(),
            program: SpawnedProgram::new(Launch::new("node"), "node".into(), None),
            redaction: Default::default(),
            preamble: Mutex::new(None),
            gate: None,
            command_lock: Mutex::new(()),
            baseline_model: None,
            baseline_thinking: None,
            service_tier: Mutex::default(),
            profile: PiProfile::Pi,
            host_capabilities: HashSet::new(),
            thread_id: ThreadId::from("test"),
            provider_instance_id: "pi".into(),
            pre_compaction: Arc::new(PreCompactionCoordinator::new()),
            pre_compaction_policy: PreCompactionPolicy::default(),
            cwd: PathBuf::from("/"),
            attachments: None,
            _subagent_gate: None,
            _external_mcp_config: None,
        },
        outbound,
        events_rx,
    )
}

/// Waits until the pump has handled every record sent before this call.
pub(super) async fn pumped(session: &PiSession, in_tx: &mpsc::UnboundedSender<Inbound>) {
    let (barrier_tx, barrier_rx) = oneshot::channel();
    session
        .shared
        .lock()
        .await
        .barriers
        .insert("pumped".into(), barrier_tx);
    in_tx
        .send(Inbound::Record(
            json!({"type":"response","id":"pumped","success":true,"data":{}}),
        ))
        .unwrap();
    barrier_rx.await.unwrap();
}

fn compact_input(id: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Compact {
            instructions: String::new(),
        },
        input_id: InputId::from(id),
        text: "/compact".into(),
        attachments: vec![],
    }]
}

#[test]
fn compact_must_not_be_folded_into_a_prompt_batch() {
    let mut batch = compact_input("compact");
    batch.push(EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        input_id: InputId::from("other"),
        text: "other".into(),
        attachments: vec![],
    });
    assert!(mixed_compact(&batch));
    assert!(!mixed_compact(&batch[..1]));
}

// A manual compaction runs as long as the model takes; Pi replies to compact only when it
// ends, so the start watchdog must stop once Pi has taken the command.
#[tokio::test(start_paused = true)]
async fn compact_start_taken_by_pi_survives_long_compaction() {
    let (session, _outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    session
        .shared
        .lock()
        .await
        .pending_prompts
        .insert("compact".into(), PendingPrompt::CompactStart);
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        session.events.clone(),
        "compact".into(),
    );
    in_tx
        .send(Inbound::Record(
            json!({"type":"compaction_start","reason":"manual"}),
        ))
        .unwrap();
    pumped(&session, &in_tx).await;
    tokio::time::advance(TIMEOUT * 3).await;
    tokio::task::yield_now().await;
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, EngineEvent::Exited { .. }),
            "killed during compaction: {event:?}"
        );
    }
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

// Pi never starting the compact (only an unrelated auto compaction) still trips the bounded
// start watchdog.
#[tokio::test(start_paused = true)]
async fn compact_start_watchdog_fires_when_pi_never_starts_compacting() {
    let (session, _outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    session
        .shared
        .lock()
        .await
        .pending_prompts
        .insert("compact".into(), PendingPrompt::CompactStart);
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        session.events.clone(),
        "compact".into(),
    );
    in_tx
        .send(Inbound::Record(
            json!({"type":"compaction_start","reason":"auto"}),
        ))
        .unwrap();
    pumped(&session, &in_tx).await;
    advance_start_watchdog().await;
    let mut exited = false;
    while let Ok(event) = events.try_recv() {
        exited |= matches!(&event, EngineEvent::Exited { reason } if reason.contains("delivery is unknown"));
    }
    assert!(
        exited,
        "watchdog must fire without a manual compaction_start"
    );
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

// A compact steer is read at the manual compaction_start, and a compact failure Pi reports
// after that does not fail the turn (v1 adapter.ts:2046-2054 only logs a failed compact
// steer).
#[tokio::test]
async fn compact_steer_read_at_compaction_start_and_later_failure_keeps_turn() {
    let (session, mut outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    assert_eq!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Accepted
    );
    let Some(Inbound::Record(record)) = outbound.recv().await else {
        panic!("compact record")
    };
    assert_eq!(record["type"], "compact");
    in_tx
        .send(Inbound::Record(
            json!({"type":"compaction_start","reason":"manual"}),
        ))
        .unwrap();
    in_tx
            .send(Inbound::Record(
                json!({"type":"compaction_end","reason":"manual","result":null,"errorMessage":"Summarization failed"}),
            ))
            .unwrap();
    in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":record["id"],"command":"compact","success":false,"error":"Summarization failed"}),
            ))
            .unwrap();
    pumped(&session, &in_tx).await;
    let seen = drain(&mut events);
    let updates: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            EngineEvent::SteerUpdated {
                input_ids, status, ..
            } => Some((input_ids.clone(), status.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        updates,
        vec![(vec![InputId::from("compact-steer")], SteerStatus::Completed)]
    );
    assert!(
        !seen.iter().any(|event| matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
        )),
        "{seen:?}"
    );
    assert!(session.shared.lock().await.turn.is_some());
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

// A compact steer answers Accepted once written, even with a dialog open (the host cannot
// answer the dialog while steer() is pending), and an unconfirmed compact never stops Pi; a
// failed reply settles it Cancelled with a fixed reason (v1 adapter.ts:2946-2962).
#[tokio::test(start_paused = true)]
async fn compact_steer_answers_once_written_and_keeps_pi_with_dialog_open() {
    let (session, mut outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    session
        .shared
        .lock()
        .await
        .requests
        .insert("dialog".into(), request(None));
    let result = session.steer("turn", compact_input("compact-steer")).await;
    assert_eq!(result, SteerResult::Accepted);
    let Some(Inbound::Record(record)) = outbound.recv().await else {
        panic!("compact record")
    };
    assert_eq!(record["type"], "compact");
    tokio::time::advance(TIMEOUT * 4).await;
    tokio::task::yield_now().await;
    in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":record["id"],"command":"compact","success":false,"error":"compact rejected RAW-PI-TEXT"}),
            ))
            .unwrap();
    pumped(&session, &in_tx).await;
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        seen.push(event);
    }
    assert!(
        !seen.iter().any(|event| matches!(
            event,
            EngineEvent::Exited { .. } | EngineEvent::TurnFinished { .. }
        )),
        "{seen:?}"
    );
    assert!(
            seen.iter().any(|event| matches!(event, EngineEvent::SteerUpdated { input_ids, status: SteerStatus::Cancelled { reason }, .. } if input_ids == &vec![InputId::from("compact-steer")] && reason == "Pi compact failed.")),
            "{seen:?}"
        );
    assert!(!format!("{seen:?}").contains("RAW-PI-TEXT"));
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

// An accepted compact steer still unconfirmed when Pi goes away is Cancelled before Exited.
#[tokio::test(start_paused = true)]
async fn unconfirmed_compact_steer_is_cancelled_before_exited() {
    let (session, mut outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    let result = session.steer("turn", compact_input("compact-steer")).await;
    assert_eq!(result, SteerResult::Accepted);
    assert!(matches!(outbound.recv().await, Some(Inbound::Record(_))));
    in_tx.send(Inbound::Closed("Pi exited".into())).unwrap();
    task.await.unwrap();
    assert!(matches!(
        events.try_recv(),
        Ok(EngineEvent::SteerUpdated {
            status: SteerStatus::Cancelled { .. },
            ..
        })
    ));
    assert!(matches!(events.try_recv(), Ok(EngineEvent::Exited { .. })));
    session.shutdown().await;
}

fn request(expiry: Option<tokio::task::AbortHandle>) -> UiRequest {
    UiRequest {
        runless: false,
        method: "select".into(),
        form: None,
        approval_key: (String::new(), String::new()),
        token: "token".into(),
        deadline: None,
        expiry,
        route: Some(super::super::dialog::Route {
            lines: vec!["option".into()],
            sentinel: "sentinel".into(),
            prefix: "prefix".into(),
        }),
    }
}

#[tokio::test]
async fn send_failure_keeps_request_and_does_not_queue_custom_answer() {
    let (session, _outbound) = test_session();
    session
        .shared
        .lock()
        .await
        .requests
        .insert("request".into(), request(None));
    session.client.conn.close_input().await;
    let answer = RequestAnswer {
        outcome: RequestOutcome::Answered,
        text: Some("custom".into()),
        answers: None,
    };
    assert!(session.answer_request("request", answer).await.is_err());
    let state = session.shared.lock().await;
    assert!(state.requests.contains_key("request"));
    assert_eq!(state.custom.total, 0);
    assert!(state.custom.queues.is_empty());
    drop(state);
    session.shutdown().await;
}

#[tokio::test]
async fn successful_answer_cancels_positive_expiry_task() {
    let (session, mut outbound) = test_session();
    // discipline-allow: test-fixed-sleep moved verbatim; a 60 s stand-in expiry timer the answer must cancel, never awaited for a result
    let timer = tokio::spawn(async { tokio::time::sleep(Duration::from_secs(60)).await });
    session
        .shared
        .lock()
        .await
        .requests
        .insert("request".into(), request(Some(timer.abort_handle())));
    session
        .answer_request(
            "request",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("option".into()),
                answers: None,
            },
        )
        .await
        .unwrap();
    assert!(timer.await.unwrap_err().is_cancelled());
    let Inbound::Record(response) = outbound.recv().await.unwrap() else {
        panic!("expected response")
    };
    assert_eq!(
        response,
        json!({"type":"extension_ui_response","id":"request","value":"option"})
    );
    assert!(session.shared.lock().await.requests.is_empty());
    session.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn positive_deadline_closes_request_and_sends_cancellation() {
    let (session, mut outbound) = test_session();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let pump_task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx.send(Inbound::Record(json!({"type":"extension_ui_request","id":"expiring","method":"input","title":"Question","timeout":1000}))).unwrap();
    assert!(matches!(
        events.recv().await,
        Some(EngineEvent::RequestOpened { .. })
    ));
    tokio::time::advance(Duration::from_millis(999)).await;
    assert!(
        session
            .shared
            .lock()
            .await
            .requests
            .contains_key("expiring")
    );
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(
        matches!(events.recv().await, Some(EngineEvent::RequestClosed { key }) if key == "expiring")
    );
    let Inbound::Record(response) = outbound.recv().await.unwrap() else {
        panic!("expected cancellation")
    };
    assert_eq!(
        response,
        json!({"type":"extension_ui_response","id":"expiring","cancelled":true})
    );
    assert!(
        session
            .answer_request(
                "expiring",
                RequestAnswer {
                    outcome: RequestOutcome::Answered,
                    text: Some("late".into()),
                    answers: None
                }
            )
            .await
            .is_err()
    );
    drop(in_tx);
    pump_task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn uncertain_steer_releases_settlement_after_idle_probe() {
    let launch = echo_pi();
    let (child, client, mut outbound) = spawn(&launch).unwrap();
    let child = Arc::new(Mutex::new(child));
    let (probe_tx, _) = mpsc::unbounded_channel();
    let (ack_tx, ack_rx) = oneshot::channel();
    let shared = Arc::new(StateLock::new(Shared {
        session_file: "/tmp/test".into(),
        turn: Some("turn".into()),
        last_turn: None,
        unowned: false,
        wake: None,
        requests: HashMap::new(),
        approvals: HashSet::new(),
        custom: CustomAnswers::default(),
        pending_prompts: HashMap::from([("steer".into(), PendingPrompt::Steer(ack_tx, None))]),
        steer_inputs: HashMap::new(),
        unread_steers: VecDeque::new(),
        idle_probe: None,
        probe_attempt: 0,
        exited: false,
        process: child.clone(),
        settled: Some(json!({"type":"agent_settled"})),
        saw_activity: true,
        agent_running: true,
        command_candidate: false,
        start_user_pending: false,
        compacting: false,
        deferred_failure: None,
        abort_pending: false,
        abort_generation: 0,
        barriers: HashMap::new(),
        goat_gate: false,
        approved_calls: HashSet::new(),
        denied: HashSet::new(),
        background_items: 0,
        owed: OwedWork::default(),
        flags: SessionFlags::default(),
        translator: Translator::new(ThreadId::from("test"), "engine".into(), "pi", "test".into()),
    }));
    let outcome = wait_steer(&shared, &client, &probe_tx, "steer", ack_rx, Duration::ZERO).await;
    assert!(matches!(outcome, SteerResult::Unknown { .. }));
    let Inbound::Record(probe) = outbound.recv().await.unwrap() else {
        panic!("expected idle probe")
    };
    assert_eq!(probe["type"], "get_state");
    assert!(shared.lock().await.pending_prompts.is_empty());
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        shared.clone(),
        event_tx,
        client.clone(),
    ));
    in_tx
        .send(Inbound::Record(
            json!({"type":"response","id":"steer","success":true}),
        ))
        .unwrap();
    in_tx.send(Inbound::Record(json!({"type":"response","id":probe["id"],"success":true,"data":{"isStreaming":false,"isCompacting":false}}))).unwrap();
    assert!(matches!(
        events.recv().await,
        Some(EngineEvent::TurnFinished {
            outcome: goat2_engine_api::TurnOutcome::Done,
            ..
        })
    ));
    assert!(shared.lock().await.turn.is_none());
    drop(in_tx);
    task.await.unwrap();
    client.conn.close_input().await;
    child.lock().await.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn missing_start_ack_exits_after_bounded_wait() {
    let (session, _inbound) = test_session();
    let (tx, mut rx) = mpsc::unbounded_channel();
    session
        .shared
        .lock()
        .await
        .pending_prompts
        .insert("start".into(), PendingPrompt::Start(None));
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        tx,
        "start".into(),
    );
    advance_start_watchdog().await;
    assert!(
        matches!(rx.try_recv(), Ok(EngineEvent::Exited { reason }) if reason.contains("delivery is unknown"))
    );
    session.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn start_ack_watch_preserves_open_dialog_and_ignores_late_timer_after_ack() {
    let (session, _inbound) = test_session();
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let mut state = session.shared.lock().await;
        state
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start(None));
        state.requests.insert(
            "dialog".into(),
            UiRequest {
                runless: false,
                method: "input".into(),
                form: None,
                approval_key: (String::new(), String::new()),
                token: "token".into(),
                deadline: None,
                expiry: None,
                route: None,
            },
        );
    }
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        tx,
        "start".into(),
    );
    tokio::time::advance(TIMEOUT).await;
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err());
    {
        let mut state = session.shared.lock().await;
        state.requests.clear();
        state.pending_prompts.remove("start");
    }
    tokio::time::advance(TIMEOUT).await;
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err());
    session.shutdown().await;
}

fn settled_before_end(events: &[EngineEvent], input: &str) -> bool {
    let settled = events.iter().position(|event| matches!(event, EngineEvent::SteerUpdated { input_ids, .. } if input_ids == &vec![InputId::from(input)]));
    let end = events.iter().position(|event| {
        matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
        )
    });
    matches!((settled, end), (Some(s), Some(e)) if s < e)
}

fn drain(events: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        seen.push(event);
    }
    seen
}

// Interrupt during an unconfirmed compact stops Pi; the accepted steer is settled first.
#[tokio::test]
async fn interrupt_settles_an_accepted_compact_steer_before_exit() {
    let (session, _outbound, mut events) = test_session_with_events();
    assert_eq!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Accepted
    );
    session.interrupt("turn").await.unwrap();
    let seen = drain(&mut events);
    assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
    session.shutdown().await;
}

// The start watchdog stops Pi; an accepted compact steer is settled before Exited.
#[tokio::test]
async fn start_watchdog_settles_an_accepted_compact_steer_before_exit() {
    let (session, mut outbound, mut events) = test_session_with_events();
    wait_for_echo_pi(&session, &mut outbound).await;
    session
        .shared
        .lock()
        .await
        .pending_prompts
        .insert("start".into(), PendingPrompt::Start(None));
    assert_eq!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Accepted
    );
    tokio::time::pause();
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        session.events.clone(),
        "start".into(),
    );
    advance_start_watchdog().await;
    tokio::time::resume();
    let seen = drain(&mut events);
    assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
    assert!(matches!(seen.last(), Some(EngineEvent::Exited { .. })));
    session.shutdown().await;
}

// A changed session file stops Pi; an accepted compact steer is settled before Exited.
#[tokio::test]
async fn changed_session_settles_an_accepted_compact_steer_before_exit() {
    let (session, _outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    assert_eq!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Accepted
    );
    let (barrier_tx, _barrier_rx) = oneshot::channel();
    session
        .shared
        .lock()
        .await
        .barriers
        .insert("barrier".into(), barrier_tx);
    in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"barrier","success":true,"data":{"sessionFile":"/tmp/other"}}),
            ))
            .unwrap();
    task.await.unwrap();
    let seen = drain(&mut events);
    assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
    session.shutdown().await;
}

// A session-file change found by a config check stops Pi; the accepted compact steer is
// settled before Exited.
#[tokio::test]
async fn config_check_settles_an_accepted_compact_steer_before_exit() {
    let (session, mut outbound, mut events) = test_session_with_launch(fake_pi(
        r#"
            const { createInterface } = require('node:readline');
            const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
            lines.on('line', (line) => {
                const request = JSON.parse(line);
                if (request.type === 'get_state') {
                    console.log(JSON.stringify({
                        type: 'response',
                        id: request.id,
                        success: true,
                        data: { sessionFile: '/tmp/other' },
                    }));
                }
            });
            console.log(JSON.stringify({ type: 'test_ready' }));
            "#,
    ));
    wait_for_fake_pi(&mut outbound).await;
    assert_eq!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Accepted
    );
    let settings = TurnSettings::new(
        goat2_contracts::ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::from("pi"),
            model: "default".into(),
            options: None,
        },
        RuntimeMode::FullAccess,
    );
    assert!(matches!(
        session.set_config(&settings).await,
        Err(EngineError::Transport(reason)) if reason.contains("Pi session file changed")
    ));
    let seen = drain(&mut events);
    assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
    session.shutdown().await;
}

// Shutdown settles an accepted compact steer (nothing will run it any more).
#[tokio::test]
async fn shutdown_settles_an_accepted_compact_steer() {
    let (session, _outbound, mut events) = test_session_with_events();
    assert_eq!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Accepted
    );
    session.shutdown().await;
    let seen = drain(&mut events);
    assert!(
        seen.iter().any(|event| matches!(
            event,
            EngineEvent::SteerUpdated {
                status: SteerStatus::Cancelled { .. },
                ..
            }
        )),
        "{seen:?}"
    );
}

// A start Pi rejects after a compact steer was written keeps the turn open until that
// compact is answered: Pi may still run it, so it is settled from Pi's answer, then the turn
// fails (a Cancelled here would let the host run the compact twice).
#[tokio::test]
async fn start_rejection_waits_for_a_written_compact_steer() {
    for compact_ok in [true, false] {
        let (session, mut outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start(None));
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        let Some(Inbound::Record(record)) = outbound.recv().await else {
            panic!("compact record")
        };
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"start","success":false,"error":"no model"}),
            ))
            .unwrap();
        pumped(&session, &in_tx).await;
        let early = drain(&mut events);
        assert!(
            !early.iter().any(|event| matches!(
                event,
                EngineEvent::SteerUpdated { .. } | EngineEvent::TurnFinished { .. }
            )),
            "{early:?}"
        );
        assert!(matches!(
            session.steer("turn", input_text("late")).await,
            SteerResult::Declined { .. }
        ));
        in_tx
                .send(Inbound::Record(
                    json!({"type":"response","id":record["id"],"command":"compact","success":compact_ok}),
                ))
                .unwrap();
        pumped(&session, &in_tx).await;
        let seen = drain(&mut events);
        assert!(
                seen.iter().any(|event| matches!(event, EngineEvent::SteerUpdated { status, .. } if compact_ok == matches!(status, SteerStatus::Completed))),
                "{seen:?}"
            );
        assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
        assert!(
            matches!(
                seen.last(),
                Some(EngineEvent::TurnFinished {
                    outcome: goat2_engine_api::TurnOutcome::Failed { .. },
                    ..
                })
            ),
            "{seen:?}"
        );
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }
}

fn input_text(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from("late"),
        text: text.into(),
        attachments: vec![],
    }]
}

// Once Exited is sent (here by the start watchdog, while the kill is still pending), a steer
// is declined without writing to Pi and nothing is emitted after Exited.
#[tokio::test]
async fn steer_after_exited_declines_and_nothing_follows_exited() {
    let (session, mut outbound, mut events) = test_session_with_events();
    wait_for_echo_pi(&session, &mut outbound).await;
    session
        .shared
        .lock()
        .await
        .pending_prompts
        .insert("start".into(), PendingPrompt::Start(None));
    let process = session.process.clone();
    let held = process.lock().await;
    tokio::time::pause();
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        session.events.clone(),
        "start".into(),
    );
    advance_start_watchdog().await;
    assert!(matches!(events.try_recv(), Ok(EngineEvent::Exited { .. })));
    tokio::time::resume();
    assert!(matches!(
        session.steer("turn", compact_input("compact-steer")).await,
        SteerResult::Declined { .. }
    ));
    drop(held);
    session.shutdown().await;
    let after = drain(&mut events);
    assert!(after.is_empty(), "events after Exited: {after:?}");
}

// Records Pi had already written when the start watchdog stopped it are not turned into
// events after Exited, and the later stream close sends no second Exited.
#[tokio::test]
async fn buffered_records_after_a_kill_emit_nothing_after_exited() {
    let (session, mut outbound, mut events) = test_session_with_events();
    wait_for_echo_pi(&session, &mut outbound).await;
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    session
        .shared
        .lock()
        .await
        .pending_prompts
        .insert("start".into(), PendingPrompt::Start(None));
    tokio::time::pause();
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        session.events.clone(),
        "start".into(),
    );
    advance_start_watchdog().await;
    assert!(matches!(events.try_recv(), Ok(EngineEvent::Exited { .. })));
    tokio::time::resume();
    for record in [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"extension_ui_request","id":"late-dialog","method":"confirm","title":"Late"}),
        json!({"type":"agent_settled"}),
    ] {
        in_tx.send(Inbound::Record(record)).unwrap();
    }
    in_tx.send(Inbound::Closed("Pi exited".into())).unwrap();
    task.await.unwrap();
    let after = drain(&mut events);
    assert!(after.is_empty(), "events after Exited: {after:?}");
    session.shutdown().await;
}

/// A stand-in Pi that never reads stdin or exits by itself: its output closes only when it
/// is killed.
fn idle_pi() -> Launch {
    fake_pi(
        r#"
            setInterval(() => {}, 60_000);
            console.log(JSON.stringify({ type: 'test_ready' }));
            "#,
    )
}

async fn wait_for_fake_pi(outbound: &mut mpsc::UnboundedReceiver<Inbound>) {
    let ready = tokio::time::timeout(Duration::from_secs(10), outbound.recv())
        .await
        .expect("fake Pi did not start");
    assert!(
        matches!(ready, Some(Inbound::Record(record)) if record["type"] == "test_ready"),
        "expected a ready record from fake Pi"
    );
}

async fn wait_for_echo_pi(session: &PiSession, outbound: &mut mpsc::UnboundedReceiver<Inbound>) {
    session
        .client
        .conn
        .send(&json!({"type":"test_ready"}))
        .await
        .unwrap();
    wait_for_fake_pi(outbound).await;
}

async fn advance_start_watchdog() {
    // A clock paused after runtime startup can land between Tokio's millisecond ticks.
    // Advance past the rounded deadline explicitly since Windows pipe reads can block
    // the paused clock's auto-advance.
    tokio::time::advance(TIMEOUT + Duration::from_millis(1)).await;
    // The engine is asked for its state first. The watchdog's own wait starts once it was polled.
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(ACK_READ + Duration::from_millis(1)).await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

/// A prompt sent behind a turn the engine started by itself (goat2-releases#4) can stay unanswered for
/// as long as that turn runs. The engine ends only once it says that it is not at work.
#[tokio::test]
async fn an_unanswered_start_waits_while_the_engine_is_at_work() {
    let (session, mut outbound, mut events) = test_session_with_events();
    wait_for_echo_pi(&session, &mut outbound).await;
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    let start = PendingPrompt::Start(None);
    let mut state = session.shared.lock().await;
    state.pending_prompts.insert("start".into(), start);
    drop(state);
    tokio::time::pause();
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        session.events.clone(),
        "start".into(),
    );
    for (state, ends) in [
        (json!({"isStreaming":true}), false),
        (
            json!({"isStreaming":false,"lifecycle":{"state":"running"}}),
            false,
        ),
        (
            json!({"isStreaming":false,"lifecycle":{"state":"done","restoring":true}}),
            false,
        ),
        (json!({"isStreaming":false,"pendingMessageCount":1}), false),
        (
            json!({"isStreaming":false,"lifecycle":{"state":"waiting_background"}}),
            true,
        ),
    ] {
        tokio::task::yield_now().await;
        tokio::time::advance(TIMEOUT + Duration::from_millis(1)).await;
        tokio::time::resume();
        let asked = tokio::time::timeout(Duration::from_secs(5), outbound.recv()).await;
        let Ok(Some(Inbound::Record(asked))) = asked else {
            panic!("the engine was not asked before {state}: {asked:?}")
        };
        assert_eq!(asked["type"], "get_state");
        assert!(events.try_recv().is_err(), "ended before it was asked");
        let reply = json!({"type":"response","id":asked["id"],"success":true,"data":state});
        in_tx.send(Inbound::Record(reply)).unwrap();
        pumped(&session, &in_tx).await;
        if ends {
            let ended = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
            assert!(
                matches!(&ended, Ok(Some(EngineEvent::Exited { reason })) if reason.contains("delivery is unknown")),
                "{ended:?}"
            );
        } else {
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            assert!(events.try_recv().is_err(), "ended while at work: {state}");
        }
        tokio::time::pause();
    }
    tokio::time::resume();
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

async fn killed(outbound: &mut mpsc::UnboundedReceiver<Inbound>) -> bool {
    // The timer only turns "never killed" into a failure; a kill closes the output at once.
    loop {
        match tokio::time::timeout(Duration::from_secs(5), outbound.recv()).await {
            Ok(Some(Inbound::Closed(_))) | Ok(None) => return true,
            Ok(Some(Inbound::Record(_))) => continue,
            Err(_) => return false,
        }
    }
}

// Pi exiting while start waits on its idle check (no prompt written yet) declines the start.
#[tokio::test]
async fn exit_during_idle_check_declines_start() {
    let (session, _outbound, _events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    let check = session.idle_barrier();
    tokio::pin!(check);
    tokio::select! {
        result = &mut check => panic!("idle check answered early: {result:?}"),
        _ = async {
            while session.shared.lock().await.barriers.is_empty() {
                tokio::task::yield_now().await;
            }
        } => {}
    }
    in_tx.send(Inbound::Closed("Pi exited".into())).unwrap();
    let result = check.await;
    assert!(
        matches!(result, Some(TurnStartResult::Declined { .. })),
        "{result:?}"
    );
    task.await.unwrap();
    session.shutdown().await;
}

// An idle check started after Exited declines at once without writing to Pi.
#[tokio::test(start_paused = true)]
async fn idle_check_after_exit_declines_without_writing() {
    let (session, mut outbound, _events) = test_session_with_events();
    session
        .shared
        .lock()
        .await
        .exit("Pi exited", &session.events);
    let started = tokio::time::Instant::now();
    let result = session.idle_barrier().await;
    assert!(
        matches!(result, Some(TurnStartResult::Declined { .. })),
        "{result:?}"
    );
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "waited for the idle check"
    );
    assert!(outbound.try_recv().is_err(), "wrote to Pi after Exited");
    session.shutdown().await;
}

// A failed write of a cached answer stops Pi like every other exit path.
#[tokio::test]
async fn pump_write_failure_stops_pi() {
    for cached in ["custom", "approval"] {
        let (session, mut outbound, mut events) = test_session_with_launch(idle_pi());
        wait_for_fake_pi(&mut outbound).await;
        {
            let mut state = session.shared.lock().await;
            if cached == "custom" {
                state
                    .custom
                    .queues
                    .insert("Pick".into(), VecDeque::from(["answer".to_owned()]));
                state.custom.total = 1;
                CUSTOM_TOTAL.fetch_add(1, Ordering::Relaxed);
            } else {
                state.approvals.insert(("Allow".into(), "run".into()));
            }
        }
        session.client.conn.close_input().await;
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        in_tx
                .send(Inbound::Record(if cached == "custom" {
                    json!({"type":"extension_ui_request","id":"q","method":"input","title":"Pick one","placeholder":""})
                } else {
                    json!({"type":"extension_ui_request","id":"q","method":"confirm","title":"Allow","message":"run"})
                }))
                .unwrap();
        task.await.unwrap();
        assert!(matches!(
            drain(&mut events).last(),
            Some(EngineEvent::Exited { .. })
        ));
        assert!(killed(&mut outbound).await, "{cached}: Pi was not stopped");
        session.shutdown().await;
    }
}

#[test]
fn pi_and_omo_factories_report_screen_approval_identity() {
    let pi = PiFactory::for_driver(EngineDriver::Pi).expect("Pi factory");
    let omo = PiFactory::for_driver(EngineDriver::Omo).expect("OmO factory");
    assert!(pi.screen_approval_identity());
    assert!(omo.screen_approval_identity());
}

#[test]
fn screen_and_goat_call_approvals_are_never_session_cached() {
    for (title, message) in [
        ("Allow Screen tool?", "Tool: goat.goat_screen_run"),
        ("Allow Screen tool?", "Tool: goat.goat_call (screen.run)"),
        ("Allow mcp__goat__goat_screen_run?", "{}"),
        ("Allow mcp__goat__goat_call?", "{}"),
        ("Allow custom?", "Tool: goat.goat_screen_run"),
        ("Allow custom?", "path: screen.run"),
        ("Allow custom?", "Tool: goat.goat_call (thread.send)"),
    ] {
        assert!(
            is_non_cacheable_approval(title, message),
            "must not cache ({title:?}, {message:?})"
        );
    }
    for (title, message) in [
        ("Allow bash?", "{\"command\":\"ls\"}"),
        ("Allow edit?", "{\"path\":\"src/main.rs\"}"),
        (
            "Allow mcp__goat__goat_thread_send?",
            "{\"threadId\":\"t1\"}",
        ),
    ] {
        assert!(
            !is_non_cacheable_approval(title, message),
            "ordinary confirm should stay cacheable ({title:?}, {message:?})"
        );
    }
}

#[tokio::test]
async fn accept_for_session_does_not_cache_screen_or_goat_call_confirm() {
    let (session, _outbound, _events) = test_session_with_events();
    let screen_key = (
        "Allow Screen tool?".to_owned(),
        "Tool: goat.goat_screen_run".to_owned(),
    );
    let bash_key = ("Allow bash?".to_owned(), "{\"command\":\"ls\"}".to_owned());
    {
        let mut state = session.shared.lock().await;
        state.requests.insert(
            "req-screen".into(),
            UiRequest {
                runless: false,
                method: "confirm".into(),
                form: None,
                approval_key: screen_key.clone(),
                token: "tok-1".into(),
                deadline: None,
                expiry: None,
                route: None,
            },
        );
        state.requests.insert(
            "req-bash".into(),
            UiRequest {
                runless: false,
                method: "confirm".into(),
                form: None,
                approval_key: bash_key.clone(),
                token: "tok-2".into(),
                deadline: None,
                expiry: None,
                route: None,
            },
        );
    }
    let accept_session = RequestAnswer {
        outcome: RequestOutcome::AcceptForSession,
        text: None,
        answers: None,
    };
    session
        .answer_request("req-screen", accept_session.clone())
        .await
        .unwrap();
    session
        .answer_request("req-bash", accept_session)
        .await
        .unwrap();
    let state = session.shared.lock().await;
    assert!(
        !state.approvals.contains(&screen_key),
        "screen confirm must never enter session approval cache"
    );
    assert!(
        state.approvals.contains(&bash_key),
        "ordinary bash confirm should still enter session approval cache"
    );
    drop(state);
    session.shutdown().await;
}

#[test]
fn collect_pi_skill_args_emits_deduped_ordered_skill_flags() {
    let root = std::env::temp_dir().join(format!(
        "pi-skill-args-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let builtin_dir = root.join("builtin-skills");
    let sc_dir = builtin_dir.join("screen-code");
    let user_dir = root.join("user-skills");
    let already_passed_dir = root.join("already-passed");
    let standalone_browser_dir = root.join("standalone-browser");
    let missing_dir = root.join("missing-skills");
    std::fs::create_dir_all(&sc_dir).unwrap();
    std::fs::create_dir_all(&user_dir).unwrap();
    std::fs::create_dir_all(&already_passed_dir).unwrap();
    std::fs::create_dir_all(&standalone_browser_dir).unwrap();
    let sc_path = sc_dir.join("SKILL.md");
    let browser_path = standalone_browser_dir.join("SKILL.md");
    std::fs::write(&sc_path, "# screen-code").unwrap();
    std::fs::write(&browser_path, "# browser").unwrap();

    let skills = goat2_engine_api::SessionSkills {
        skill_dirs: vec![
            PathBuf::new(),
            builtin_dir.clone(),
            missing_dir,
            already_passed_dir.clone(),
            builtin_dir.clone(),
            user_dir.clone(),
        ],
        screen_code_skill_path: Some(sc_path),
        browser_skill_path: Some(browser_path),
        ..Default::default()
    };
    let existing_args =
        resolve_launch_args(&[format!("--skill={}", already_passed_dir.display())], "Pi").unwrap();

    let emitted: Vec<String> = collect_pi_skill_args(&skills, &existing_args)
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        emitted,
        vec![
            "--skill".to_string(),
            builtin_dir.to_string_lossy().into_owned(),
            "--skill".to_string(),
            user_dir.to_string_lossy().into_owned(),
            "--skill".to_string(),
            standalone_browser_dir.to_string_lossy().into_owned(),
        ]
    );

    // Respect explicit `--no-skills` in user launch args.
    let no_skills_args = resolve_launch_args(&["--no-skills".to_owned()], "Pi").unwrap();
    assert!(collect_pi_skill_args(&skills, &no_skills_args).is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn detects_plan_mode_from_runtime_mode_or_model_options() {
    let base = |runtime_mode: RuntimeMode,
                options: Option<Vec<goat2_contracts::ProviderOptionSelection>>| {
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: goat2_contracts::ProviderInstanceId::from("pi"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::from("pi"),
                model: "default".into(),
                options,
            },
            runtime_mode,
            cwd: "/tmp".into(),
        }
    };

    assert!(!is_plan_engine_config(&base(RuntimeMode::FullAccess, None)));
    assert!(!is_plan_engine_config(&base(
        RuntimeMode::ApprovalRequired,
        None
    )));
    assert!(is_plan_engine_config(&base(
        RuntimeMode::Unknown("plan".into()),
        None
    )));
    let mut explicit_default = base(RuntimeMode::Unknown("plan".into()), None);
    explicit_default.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Default);
    assert!(!is_plan_engine_config(&explicit_default));
    assert!(is_plan_engine_config(&base(
        RuntimeMode::Unknown("session/planMode".into()),
        None
    )));
    assert!(!is_plan_engine_config(&base(
        RuntimeMode::Unknown("default".into()),
        None
    )));

    for key in [
        "mode",
        "interactionMode",
        "permissionMode",
        "collaborationMode",
    ] {
        let cfg = base(
            RuntimeMode::FullAccess,
            Some(vec![goat2_contracts::ProviderOptionSelection {
                id: key.into(),
                value: ProviderOptionSelectionValue::Text("plan".into()),
            }]),
        );
        assert!(
            is_plan_engine_config(&cfg),
            "expected plan for option {key}"
        );
        let mut explicit_default = cfg.clone();
        explicit_default.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Default);
        assert!(
            !is_plan_engine_config(&explicit_default),
            "explicit Default must override option {key}"
        );

        let non_plan = base(
            RuntimeMode::FullAccess,
            Some(vec![goat2_contracts::ProviderOptionSelection {
                id: key.into(),
                value: ProviderOptionSelectionValue::Text("default".into()),
            }]),
        );
        assert!(
            !is_plan_engine_config(&non_plan),
            "expected non-plan for option {key}"
        );
    }

    let unrelated = base(
        RuntimeMode::FullAccess,
        Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "thinking".into(),
            value: ProviderOptionSelectionValue::Text("plan".into()),
        }]),
    );
    assert!(!is_plan_engine_config(&unrelated));
}

#[tokio::test]
async fn dropped_interrupt_clears_abort_pending_and_finishes_deferred_settlement() {
    let (session, mut outbound, mut events) = test_session_with_events();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    {
        let mut interrupt = Box::pin(session.interrupt("turn"));
        let msg = tokio::select! {
            _ = &mut interrupt => panic!("interrupt must wait for abort response"),
            msg = outbound.recv() => msg.expect("abort request"),
        };
        let Inbound::Record(req) = msg else {
            panic!("expected abort record");
        };
        assert_eq!(req["type"], "abort");
        assert!(session.shared.lock().await.abort_pending);

        // Agent settles while abort is still in flight; pump stores `settled` and defers probing.
        in_tx
            .send(Inbound::Record(json!({"type": "agent_settled"})))
            .unwrap();
        let (barrier_tx, barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("abort-settle-sync".into(), barrier_tx);
        in_tx
            .send(Inbound::Record(json!({
                "type": "response",
                "id": "abort-settle-sync",
                "success": true,
                "data": {"isStreaming": false}
            })))
            .unwrap();
        barrier_rx.await.unwrap();
        assert!(session.shared.lock().await.settled.is_some());
        assert!(session.shared.lock().await.idle_probe.is_none());
        // Dropping `interrupt` here must clear `abort_pending` AND trigger the deferred idle probe.
    }
    assert!(
        !session.shared.lock().await.abort_pending,
        "dropping interrupt future must clear abort_pending"
    );
    let Inbound::Record(probe) = tokio::time::timeout(Duration::from_secs(3), outbound.recv())
        .await
        .expect("dropped interrupt must trigger deferred idle probe")
        .expect("probe record")
    else {
        panic!("expected get_state probe record");
    };
    assert_eq!(probe["type"], "get_state");
    in_tx
        .send(Inbound::Record(json!({
            "type": "response",
            "id": probe["id"],
            "success": true,
            "data": {"isStreaming": false, "isCompacting": false, "pendingMessageCount": 0}
        })))
        .unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .expect("TurnFinished after deferred probe")
            .expect("event")
        {
            EngineEvent::TurnFinished { .. } => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn unowned_wake_buffer_compacts_deltas_and_adopts_settled_output() {
    let (session, mut outbound, mut events) = test_session_with_events();
    session.shared.lock().await.turn = None;
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        session.events.clone(),
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({"type": "agent_start"})))
        .unwrap();
    let EngineEvent::ContinuationRequested { key, .. } = events.recv().await.expect("wake offer")
    else {
        panic!("expected ContinuationRequested");
    };
    for i in 0..4_200 {
        in_tx
            .send(Inbound::Record(json!({
                "type": "message_update",
                "assistantMessageEvent": {
                    "type": "text_delta",
                    "contentIndex": 0,
                    "delta": format!("chunk-{i} ")
                }
            })))
            .unwrap();
    }
    in_tx
        .send(Inbound::Record(json!({
            "type": "message_update",
            "assistantMessageEvent": {
                "type": "text_end",
                "contentIndex": 0,
                "content": "final wake output"
            }
        })))
        .unwrap();
    in_tx
        .send(Inbound::Record(json!({
            "type": "message_end",
            "message": {"role": "assistant", "stopReason": "stop"}
        })))
        .unwrap();
    in_tx
        .send(Inbound::Record(json!({"type": "agent_settled"})))
        .unwrap();
    let (barrier_tx, barrier_rx) = oneshot::channel();
    session
        .shared
        .lock()
        .await
        .barriers
        .insert("wake-sync".into(), barrier_tx);
    in_tx
        .send(Inbound::Record(json!({
            "type": "response",
            "id": "wake-sync",
            "success": true,
            "data": {"isStreaming": false}
        })))
        .unwrap();
    barrier_rx.await.unwrap();
    let len = session
        .shared
        .lock()
        .await
        .wake
        .as_ref()
        .map(|(_, records)| records.len())
        .unwrap_or(0);
    assert!(len <= 4_096, "wake record buffer must stay bounded: {len}");

    // Adopt the settled wake via start_continuation: idle probe must start and finish the turn
    // with the preserved final output.
    let res = session
        .start_continuation(
            &key,
            Vec::new(),
            &TurnSettings::new(
                goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::new("pi"),
                    model: "m".into(),
                    options: None,
                },
                RuntimeMode::FullAccess,
            ),
        )
        .await;
    assert!(
        matches!(res, TurnStartResult::Accepted { .. }),
        "expected continuation accepted: {res:?}"
    );
    let Inbound::Record(probe) = tokio::time::timeout(Duration::from_secs(3), outbound.recv())
        .await
        .expect("idle probe must be sent for settled wake")
        .expect("probe record")
    else {
        panic!("expected get_state probe record");
    };
    assert_eq!(probe["type"], "get_state");
    in_tx
        .send(Inbound::Record(json!({
            "type": "response",
            "id": probe["id"],
            "success": true,
            "data": {"isStreaming": false, "isCompacting": false, "pendingMessageCount": 0}
        })))
        .unwrap();

    let mut saw_final_text = false;
    let mut saw_finished = false;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("event before finish")
    {
        match ev {
            EngineEvent::ItemCompleted { item, .. } => {
                if let goat2_contracts::TurnItemBody::AssistantMessage { text, .. } = item.body
                    && text.contains("final wake output")
                {
                    saw_final_text = true;
                }
            }
            EngineEvent::TurnFinished { .. } => {
                saw_finished = true;
                break;
            }
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    assert!(saw_final_text, "preserved text_end content must be emitted");
    assert!(saw_finished, "adopted settled wake must finish cleanly");
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[tokio::test]
async fn unowned_wake_non_delta_overflow_fails_session_visibly() {
    let (session, _outbound) = test_session();
    session.shared.lock().await.turn = None;
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let task = tokio::spawn(pump(
        in_rx,
        VecDeque::new(),
        session.shared.clone(),
        event_tx,
        session.client.clone(),
    ));
    in_tx
        .send(Inbound::Record(json!({"type": "agent_start"})))
        .unwrap();
    for i in 0..4_100 {
        in_tx
            .send(Inbound::Record(json!({
                "type": "message_end",
                "message": {"role": "assistant", "stopReason": "stop", "n": i}
            })))
            .unwrap();
    }
    let mut withdrawn = false;
    let mut exited_reason = None;
    while let Some(ev) = tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("overflow event")
    {
        match ev {
            EngineEvent::ContinuationWithdrawn { .. } => withdrawn = true,
            EngineEvent::Exited { reason } => {
                exited_reason = Some(reason);
                break;
            }
            _ => {}
        }
    }
    assert!(withdrawn, "overflow must withdraw pending continuation");
    let reason = exited_reason.expect("overflow must exit visibly");
    assert!(
        reason.contains("buffered event limit"),
        "unexpected exit reason: {reason}"
    );
    drop(in_tx);
    task.await.unwrap();
    session.shutdown().await;
}

#[test]
fn pi_capabilities_advertise_native_resume() {
    let caps = crate::capabilities::for_driver(&EngineDriver::Pi).expect("pi capabilities");
    assert_eq!(caps.turns.supports_native_resume, Some(true));
}

#[tokio::test(start_paused = true)]
async fn a_question_the_agent_does_not_wait_for_keeps_no_dead_prompt_alive() {
    let (session, _inbound) = test_session();
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let mut state = session.shared.lock().await;
        state
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start(None));
        let mut question = request(None);
        question.runless = true;
        question.method = "question".into();
        question.form = Some(Form::Questions(Vec::new()));
        state.requests.insert("later".into(), question);
    }
    watch_start_ack(
        session.shared.clone(),
        session.client.clone(),
        tx,
        "start".into(),
    );
    let event = tokio::time::timeout(TIMEOUT * 2, rx.recv()).await;
    assert!(
        matches!(event, Ok(Some(EngineEvent::Exited { .. }))),
        "{event:?}"
    );
}
