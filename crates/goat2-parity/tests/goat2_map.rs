use goat2_contracts::log::{InputChanged, InputMode, LogEvent};
use goat2_parity::{
    goat2_map::AliasMap,
    trace::{QueueOp, TraceEvent},
};
#[test]
fn input_changed_and_unknown() {
    let mut aliases = AliasMap::default();
    aliases.register_request_mode("req", "i", goat2_parity::scenario::SendMode::Queue);
    let accepted: LogEvent = serde_json::from_value(serde_json::json!({"type":"input.accepted", "inputId":"raw", "from":{"kind":"user"}, "mode":"followup", "text":"x", "clientRequestId":"req"})).unwrap();
    aliases.map("t", &accepted).unwrap();
    let mut e = InputChanged {
        input_id: "raw".into(),
        text: Some("edit".into()),
        position: Some(2),
        mode: Some(InputMode::Steer),
        cancelled: Some(true),
        starts_run: None,
    };
    let events = aliases
        .map("t", &LogEvent::InputChanged(e.clone()))
        .unwrap();
    assert!(matches!(
        &events[..],
        [
            TraceEvent::QueueChanged {
                op: QueueOp::Edited,
                ..
            },
            TraceEvent::QueueChanged {
                op: QueueOp::Reordered,
                position: Some(2),
                ..
            },
            TraceEvent::QueueChanged {
                op: QueueOp::Promoted,
                ..
            },
            TraceEvent::QueueChanged {
                op: QueueOp::Cancelled,
                ..
            }
        ]
    ));
    e.cancelled = Some(false);
    assert!(
        aliases
            .map("t", &LogEvent::InputChanged(e.clone()))
            .is_err()
    );
    e.cancelled = None;
    e.mode = Some(InputMode::Followup);
    assert!(
        aliases
            .map("t", &LogEvent::InputChanged(e.clone()))
            .is_err()
    );
    e.mode = None;
    e.text = None;
    e.position = None;
    assert!(aliases.map("t", &LogEvent::InputChanged(e)).is_err());
    let mut incomplete = false;
    assert!(
        aliases
            .map_line("t", r#"{"v":1,"seq":1,"type":"future"}"#, &mut incomplete)
            .unwrap()
            .is_empty()
    );
    assert!(incomplete);
}

#[test]
fn maps_aliases_and_correlates_child_wakes() {
    use goat2_parity::trace::WakeState;
    let event = |v| serde_json::from_value::<LogEvent>(v).unwrap();
    let mut m = AliasMap::default();
    let child_started = event(
        serde_json::json!({"type":"child.started","childThreadId":"raw-child","task":"task","byItemId":"item"}),
    );
    assert!(m.map("parent", &child_started).is_err());
    m.register_child("raw-child", "kid");
    assert!(
        matches!(&m.map("parent",&child_started).unwrap()[..], [TraceEvent::ChildStarted{child,..}] if child=="kid")
    );
    let report = event(
        serde_json::json!({"type":"child.reported","childThreadId":"raw-child","childRunId":null,"status":"completed","summary":"ok","childCursor":{"epoch":"e","seq":1}}),
    );
    assert!(
        matches!(&m.map("parent",&report).unwrap()[..], [TraceEvent::ChildReported{child,..}] if child=="kid")
    );
    m.bind_child_input("child-input", "w1").unwrap();
    let accepted = event(
        serde_json::json!({"type":"input.accepted","inputId":"child-input","from":{"kind":"child","threadId":"raw-child"},"mode":"followup","text":"hello","clientRequestId":"generated"}),
    );
    assert!(
        matches!(&m.map("parent",&accepted).unwrap()[..], [TraceEvent::InputAccepted{input,..}] if input=="kid#1")
    );
    let started = event(
        serde_json::json!({"type":"run.started","runId":"raw-run","inputIds":["child-input"],"generation":1,"engineRef":null}),
    );
    assert!(
        matches!(&m.map("parent",&started).unwrap()[..], [TraceEvent::RunStarted{run,inputs,..},TraceEvent::ParentWoken{child,wake,state:WakeState::Started,..}] if run=="r1" && inputs== &["kid#1"] && child=="kid" && wake=="w1")
    );
    let delivered = event(
        serde_json::json!({"type":"input.delivered","inputId":"child-input","runId":"raw-run","as":"steer","outcome":"accepted"}),
    );
    assert!(
        matches!(&m.map("parent",&delivered).unwrap()[..], [TraceEvent::SteerApplied{run,input,..},TraceEvent::ParentWoken{state:WakeState::Steered,..}] if run=="r1" && input=="kid#1")
    );
    let missing = event(serde_json::json!({"type":"input.changed","inputId":"missing","text":"x"}));
    assert!(m.map("parent", &missing).is_err());
    assert!(m.map("other-thread", &started).is_err());
}

#[test]
fn inflight_steer_in_fold_never_proves_enqueue() {
    use goat2_contracts::log::{Fold, InputSource, QueuedInput};
    let mut fold = Fold {
        active_run_id: Some("run".into()),
        ..Default::default()
    };
    fold.queued_inputs.push(QueuedInput {
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: "raw".into(),
        text: "x".into(),
        mode: InputMode::Steer,
        source: InputSource::User,
        attachments: vec![],
        context_records: vec![],
        model_override: None,
        quoted_message: None,
    });
    let mut aliases = AliasMap::default();
    aliases.register_request("req", "i");
    let event: LogEvent=serde_json::from_value(serde_json::json!({"type":"input.accepted","inputId":"raw","from":{"kind":"user"},"mode":"steer","text":"x","clientRequestId":"req"})).unwrap();
    assert!(fold.active_run_id.is_some());
    assert!(!aliases.map("t", &event).unwrap().iter().any(|e| matches!(
        e,
        TraceEvent::QueueChanged {
            op: QueueOp::Enqueued,
            ..
        }
    )));
}

/// thread.changed settle fields become thread.state, folded over the thread's changes, with
/// settledAt placed against the last activity in the log and the host start that wrote it.
#[test]
fn settle_changes_map_to_thread_state() {
    use goat2_parity::trace::{SettleOverride, SettledAt};
    let event = |v| serde_json::from_value::<LogEvent>(v).unwrap();
    let at = |s: &str| format!("2026-11-29T10:00:{s}Z");
    let state = |events: Vec<TraceEvent>| match &events[..] {
        [
            TraceEvent::ThreadState {
                settled,
                settled_override,
                settled_at,
                ..
            },
        ] => (*settled, settled_override.clone(), settled_at.clone()),
        other => panic!("expected one thread.state, got {other:?}"),
    };
    let settle = |settled_at: &str| {
        event(
            serde_json::json!({"type":"thread.changed","settledOverride":"settled","settledAt":settled_at}),
        )
    };
    let mut m = AliasMap::default();
    m.register_host_start(ms("2026-11-29T10:00:00.000Z"));
    let started = event(
        serde_json::json!({"type":"run.started","runId":"raw-run","inputIds":[],"generation":1,"engineRef":null}),
    );
    // The log keeps microseconds; settledAt has milliseconds (the host's format_ms).
    m.map_at("t", &started, Some(&at("01.000700"))).unwrap();
    m.register_host_start(ms(&at("05.000")));
    assert_eq!(
        state(
            m.map_at("t", &settle(&at("01.000")), Some(&at("05.100")))
                .unwrap()
        ),
        (true, SettleOverride::Settled, Some(SettledAt::LastActivity))
    );
    let unsettle = event(
        serde_json::json!({"type":"thread.changed","settledOverride":"active","settledAt":null,"unsettledAt":at("05.110")}),
    );
    assert_eq!(
        state(m.map_at("t", &unsettle, Some(&at("05.110"))).unwrap()),
        (false, SettleOverride::Active, None)
    );
    assert_eq!(
        state(
            m.map_at("t", &settle(&at("03.000")), Some(&at("05.200")))
                .unwrap()
        ),
        (
            true,
            SettleOverride::Settled,
            Some(SettledAt::BeforeHostStart)
        )
    );
    assert_eq!(
        state(
            m.map_at("t", &settle(&at("05.150")), Some(&at("05.200")))
                .unwrap()
        ),
        (
            true,
            SettleOverride::Settled,
            Some(SettledAt::SinceHostStart)
        )
    );
    // A line with no time, or written before any host start the runner knows, cannot be placed.
    assert_eq!(
        state(m.map("t", &settle(&at("05.150"))).unwrap()),
        (true, SettleOverride::Settled, Some(SettledAt::Unknown))
    );
    // A message clears the override: none, not active.
    let message = event(
        serde_json::json!({"type":"thread.changed","settledOverride":null,"settledAt":null,"unsettledAt":at("06.000")}),
    );
    assert_eq!(
        state(m.map_at("t", &message, Some(&at("06.000"))).unwrap()),
        (false, SettleOverride::None, None)
    );
    // Only the settle fields make a thread.state.
    let title = event(serde_json::json!({"type":"thread.changed","title":"renamed"}));
    assert!(
        m.map_at("t", &title, Some(&at("06.100")))
            .unwrap()
            .is_empty()
    );
    let mut fresh = AliasMap::default();
    assert_eq!(
        state(
            fresh
                .map_at("t", &settle(&at("05.150")), Some(&at("05.200")))
                .unwrap()
        ),
        (true, SettleOverride::Settled, Some(SettledAt::Unknown))
    );
}

fn ms(rfc3339: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .timestamp_millis()
}

#[test]
fn child_input_aliases_follow_report_order_even_if_admitted_in_reverse() {
    let event = |v| serde_json::from_value::<LogEvent>(v).unwrap();
    let mut m = AliasMap::default();
    m.register_child("child", "kid");
    let report = event(
        serde_json::json!({"type":"child.reported","childThreadId":"child","childRunId":null,"status":"completed","summary":"ok","childCursor":{"epoch":"e","seq":1}}),
    );
    m.map("parent", &report).unwrap();
    m.map("parent", &report).unwrap();
    m.bind_child_input("one", "w1").unwrap();
    assert!(m.bind_child_input("another", "w1").is_err());
    m.bind_child_input("two", "w2").unwrap();
    for (raw, expected) in [("two", "kid#2"), ("one", "kid#1")] {
        let accepted = event(
            serde_json::json!({"type":"input.accepted","inputId":raw,"from":{"kind":"child","threadId":"child"},"mode":"steer","text":"x","clientRequestId":"req"}),
        );
        assert!(
            matches!(&m.map("parent", &accepted).unwrap()[..], [TraceEvent::InputAccepted { input, .. }] if input == expected)
        );
    }
}

fn frozen_event(tag: &str) -> LogEvent {
    let line = include_str!("../../goat2-contracts/tests/frozen_v1/goat.jsonl")
        .lines()
        .find(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == tag)
        .unwrap();
    serde_json::from_str(line).unwrap()
}
fn prepared_aliases() -> AliasMap {
    let mut m = AliasMap::default();
    m.register_request_mode("cr-1", "i1", goat2_parity::scenario::SendMode::Queue);
    m.register_request_mode("cr-2", "i2", goat2_parity::scenario::SendMode::Queue);
    m.register_child("thr-worker-1", "kid");
    m.map("t", &frozen_event("input.accepted")).unwrap();
    m.map("t", &frozen_event("run.started")).unwrap();
    m
}
macro_rules! frozen_mapping {
    ($name:ident, $tag:literal, $expected:expr) => {
        #[test]
        fn $name() {
            let mut m = prepared_aliases();
            let event = frozen_event($tag);
            let actual = m.map("t", &event).unwrap();
            let expected: Vec<TraceEvent> = serde_json::from_value($expected).unwrap();
            assert_eq!(actual, expected);
        }
    };
}
/// thread.created carries the engine's provider instance and cwd; with no workspace registered
/// the cwd stays as the host logged it.
#[test]
fn map_thread_created() {
    let mut m = prepared_aliases();
    let event = frozen_event("thread.created");
    let LogEvent::ThreadCreated(created) = &event else {
        panic!("{event:?}")
    };
    let expected: Vec<TraceEvent> = serde_json::from_value(serde_json::json!([{"kind":"thread.created","thread":"t","threadKind":"bot","model":"gpt-6.1-terra","runtimeMode":"auto","provider":"codex","cwd":created.engine.cwd}])).unwrap();
    assert_eq!(m.map("t", &event).unwrap(), expected);
}
frozen_mapping!(map_thread_changed, "thread.changed", serde_json::json!([]));
frozen_mapping!(
    map_input_accepted,
    "input.accepted",
    serde_json::json!([{"kind":"input.accepted","thread":"t","input":"i1","from":"user","mode":"queue","text":"Review PR #12 and tell me what is risky."}])
);
frozen_mapping!(
    map_input_delivered,
    "input.delivered",
    serde_json::json!([])
);
frozen_mapping!(
    map_run_started,
    "run.started",
    serde_json::json!([{"kind":"run.started","thread":"t","run":"r1","inputs":["i1"]}])
);
frozen_mapping!(map_run_accepted, "run.accepted", serde_json::json!([]));
frozen_mapping!(map_item_completed, "item.completed", serde_json::json!([]));
frozen_mapping!(
    map_request_opened,
    "request.opened",
    serde_json::json!([{"kind":"request.opened","thread":"t","request":"q1","requestKind":"approval"}])
);
/// A resolved request keeps the alias it opened under; one never opened is unmapped.
#[test]
fn map_request_resolved() {
    let mut m = prepared_aliases();
    assert!(m.map("t", &frozen_event("request.resolved")).is_err());
    m.map("t", &frozen_event("request.opened")).unwrap();
    let expected: Vec<TraceEvent> = serde_json::from_value(
        serde_json::json!([{"kind":"request.resolved","thread":"t","request":"q1","outcome":"accept"}]),
    )
    .unwrap();
    assert_eq!(
        m.map("t", &frozen_event("request.resolved")).unwrap(),
        expected
    );
    // A second request gets the next alias; reopening the first keeps q1.
    let second: LogEvent = serde_json::from_value(serde_json::json!({"type":"request.opened","requestId":"req-2","runId":"run-1","itemId":"item-4","kind":"question","summary":"Which?"})).unwrap();
    assert!(matches!(
        &m.map("t", &second).unwrap()[..],
        [TraceEvent::RequestOpened { request, .. }] if request == "q2"
    ));
}

/// thread.created names its main thread and parent by scenario alias; an unknown one is unmapped.
#[test]
fn map_side_chat_creation_and_archive() {
    use goat2_parity::goat2_map::alias_stamps;
    let created = |side: &str| -> LogEvent {
        serde_json::from_value(serde_json::json!({"type":"thread.created","kind":"user","title":"Side chat: x","projectId":null,"botId":null,"parent":null,"sideChatOf":side,"engine":{"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"gpt-6-luna"},"runtimeMode":"approval-required","cwd":"/w"},"followUpMode":"steer"})).unwrap()
    };
    let mut m = AliasMap::default();
    assert!(m.map("side", &created("thr-main")).is_err());
    let mut m = AliasMap::default();
    m.register_thread("thr-main", "main");
    let expected: Vec<TraceEvent> = serde_json::from_value(serde_json::json!([{"kind":"thread.created","thread":"side","threadKind":"user","sideChatOf":"main","model":"gpt-6-luna","runtimeMode":"approval-required","provider":"codex","cwd":"/w"}])).unwrap();
    assert_eq!(m.map("side", &created("thr-main")).unwrap(), expected);
    let changed = |at: serde_json::Value| -> LogEvent {
        serde_json::from_value(serde_json::json!({"type":"thread.changed","archivedAt":at}))
            .unwrap()
    };
    let mut events = Vec::new();
    for at in [
        serde_json::json!("2026-11-29T00:00:00.123Z"),
        serde_json::json!("2026-11-29T00:00:01.123456789Z"),
        serde_json::Value::Null,
    ] {
        events.extend(m.map("side", &changed(at)).unwrap());
    }
    let mut main = AliasMap::default();
    events.extend(
        main.map(
            "main",
            &changed(serde_json::json!("2026-11-29T00:00:01.123456789Z")),
        )
        .unwrap(),
    );
    alias_stamps(&mut events);
    let expected: Vec<TraceEvent> = serde_json::from_value(serde_json::json!([
        {"kind":"thread.archived","thread":"side","archived":true,"stamp":"a1"},
        {"kind":"thread.archived","thread":"side","archived":true,"stamp":"a2"},
        {"kind":"thread.archived","thread":"side","archived":false},
        {"kind":"thread.archived","thread":"main","archived":true,"stamp":"a2"}
    ]))
    .unwrap();
    assert_eq!(events, expected);
    // A thread kind this build does not know is unmapped, not guessed.
    let mut unknown = serde_json::to_value(created("thr-main")).unwrap();
    unknown["kind"] = "robot".into();
    let unknown: LogEvent = serde_json::from_value(unknown).unwrap();
    assert!(m.map("side", &unknown).is_err());
}

/// A thread.created cwd at or under the run's workspace is written `<workspace>`; a folder that
/// only shares the workspace's name as a prefix, or any other folder, keeps the logged path.
#[test]
fn thread_created_cwd_names_the_workspace() {
    let cwd_of = |workspace: Option<&str>, cwd: &str| {
        let mut m = AliasMap::default();
        if let Some(w) = workspace {
            m.register_workspace(w);
        }
        let event: LogEvent = serde_json::from_value(serde_json::json!({"type":"thread.created","kind":"user","title":"t","projectId":null,"botId":null,"parent":null,"engine":{"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"auto-accept-edits","cwd":cwd},"followUpMode":"steer"})).unwrap();
        match &m.map("main", &event).unwrap()[..] {
            [TraceEvent::ThreadCreated { cwd, provider, .. }] => {
                assert_eq!(provider.as_deref(), Some("codex"));
                cwd.clone().unwrap()
            }
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        cwd_of(Some("/run/workspace"), "/run/workspace"),
        "<workspace>"
    );
    assert_eq!(
        cwd_of(Some("/run/workspace/"), "/run/workspace"),
        "<workspace>"
    );
    assert_eq!(
        cwd_of(Some("/run/workspace"), "/run/workspace/sub/"),
        "<workspace>/sub"
    );
    assert_eq!(
        cwd_of(Some("/run/workspace"), "/run/workspace2"),
        "/run/workspace2"
    );
    assert_eq!(cwd_of(Some("/run/workspace"), "/home/me"), "/home/me");
    assert_eq!(cwd_of(None, "/run/workspace"), "/run/workspace");
}
frozen_mapping!(
    map_run_finished,
    "run.finished",
    serde_json::json!([{"kind":"run.finished","thread":"t","run":"r1","status":"done"}])
);
frozen_mapping!(
    map_child_started,
    "child.started",
    serde_json::json!([{"kind":"child.started","thread":"t","child":"kid"}])
);
frozen_mapping!(
    map_child_reported,
    "child.reported",
    serde_json::json!([{"kind":"child.reported","thread":"t","child":"kid","status":"completed"}])
);
frozen_mapping!(map_user_notified, "user.notified", serde_json::json!([]));
frozen_mapping!(map_checkpoint, "checkpoint", serde_json::json!([]));
#[test]
fn map_input_changed() {
    let mut m = prepared_aliases();
    let accepted: LogEvent = serde_json::from_value(serde_json::json!({"type":"input.accepted","inputId":"in-2","from":{"kind":"user"},"mode":"followup","text":"Also check the migration","clientRequestId":"cr-2"})).unwrap();
    m.map("t", &accepted).unwrap();
    let expected: Vec<TraceEvent> = serde_json::from_value(serde_json::json!([{"kind":"queue.changed","thread":"t","input":"i2","op":"edited","text":"Also check the migration and the rollback"}])).unwrap();
    assert_eq!(
        m.map("t", &frozen_event("input.changed")).unwrap(),
        expected
    );
}
#[test]
fn checkpoint_with_inflight_steer_does_not_emit_queue_changed() {
    use goat2_contracts::log::{InputSource, QueuedInput};
    let LogEvent::Checkpoint(mut checkpoint) = frozen_event("checkpoint") else {
        panic!("checkpoint fixture")
    };
    checkpoint.fold.active_run_id = Some("run".into());
    checkpoint.fold.queued_inputs = vec![QueuedInput {
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: "steer".into(),
        text: "x".into(),
        mode: InputMode::Steer,
        source: InputSource::User,
        attachments: vec![],
        context_records: vec![],
        model_override: None,
        quoted_message: None,
    }];
    assert!(
        prepared_aliases()
            .map("t", &LogEvent::Checkpoint(checkpoint))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn map_input_delivered_refused_fails_closed() {
    let mut m = prepared_aliases();
    let mut value = serde_json::to_value(frozen_event("input.delivered")).unwrap();
    value["outcome"] = serde_json::json!("refused");
    let event: LogEvent = serde_json::from_value(value).unwrap();
    let actual = m.map("t", &event).unwrap();
    assert!(
        matches!(actual.as_slice(), [TraceEvent::InputRefused { code, .. }] if code == "delivery_refused"),
        "{actual:?}"
    );
}

#[test]
fn requested_queue_observed_as_steer_keeps_steer() {
    use goat2_parity::scenario::SendMode;
    let mut m = AliasMap::default();
    m.register_request_mode("req", "i1", SendMode::Queue);
    let event: LogEvent = serde_json::from_value(serde_json::json!({"type":"input.accepted","inputId":"raw","from":{"kind":"user"},"mode":"steer","text":"x","clientRequestId":"req"})).unwrap();
    let out = m.map("t", &event).unwrap();
    assert!(
        matches!(
            out.as_slice(),
            [TraceEvent::InputAccepted {
                mode: SendMode::Steer,
                ..
            }]
        ),
        "{out:?}"
    );
}

#[test]
fn requested_steer_or_interrupt_observed_as_followup_keeps_observed_queue() {
    use goat2_parity::scenario::SendMode;
    for (requested, observed) in [
        (SendMode::Steer, "followup"),
        (SendMode::Steer, "collect"),
        (SendMode::Interrupt, "followup"),
        (SendMode::Interrupt, "collect"),
    ] {
        let mut m = AliasMap::default();
        m.register_request_mode("req", "i1", requested.clone());
        let event: LogEvent = serde_json::from_value(serde_json::json!({"type":"input.accepted","inputId":"raw","from":{"kind":"user"},"mode":observed,"text":"x","clientRequestId":"req"})).unwrap();
        let out = m.map("t", &event).unwrap();
        assert!(
            matches!(
                out.as_slice(),
                [TraceEvent::InputAccepted {
                    mode: SendMode::Queue,
                    ..
                }]
            ),
            "requested {requested:?} observed {observed}: {out:?}"
        );
    }
}

#[test]
fn requested_start_observed_as_followup_maps_to_start() {
    use goat2_parity::scenario::SendMode;
    let mut m = AliasMap::default();
    m.register_request_mode("req", "i1", SendMode::Start);
    let event: LogEvent = serde_json::from_value(serde_json::json!({"type":"input.accepted","inputId":"raw","from":{"kind":"user"},"mode":"followup","text":"x","clientRequestId":"req"})).unwrap();
    let out = m.map("t", &event).unwrap();
    assert!(
        matches!(
            out.as_slice(),
            [TraceEvent::InputAccepted {
                mode: SendMode::Start,
                ..
            }]
        ),
        "{out:?}"
    );
}

/// GOAT 2 logs start_thread's input, and a steer to an idle thread, as steer; requested start with
/// no active run maps to start, while a steer during a run stays steer.
#[test]
fn idle_steer_requested_as_start_is_start() {
    use goat2_parity::scenario::SendMode;
    let accepted = |id: &str, req: &str| -> LogEvent {
        serde_json::from_value(serde_json::json!({"type":"input.accepted","inputId":id,"from":{"kind":"user"},"mode":"steer","text":"x","clientRequestId":req})).unwrap()
    };
    let run = |kind: &str, input: &str| -> LogEvent {
        serde_json::from_value(match kind {
            "run.started" => serde_json::json!({"type":"run.started","runId":"run-1","inputIds":[input],"generation":1,"engineRef":null}),
            _ => serde_json::json!({"type":"run.finished","runId":"run-1","outcome":"completed"}),
        })
        .unwrap()
    };
    let mode_of = |events: Vec<TraceEvent>| match &events[0] {
        TraceEvent::InputAccepted { mode, .. } => mode.clone(),
        other => panic!("{other:?}"),
    };
    let mut m = AliasMap::default();
    m.register_request_mode("a", "i1", SendMode::Start);
    m.register_request_mode("b", "i2", SendMode::Start);
    m.register_request_mode("c", "i3", SendMode::Steer);
    assert_eq!(
        mode_of(m.map("t", &accepted("in-1", "a")).unwrap()),
        SendMode::Start
    );
    m.map("t", &run("run.started", "in-1")).unwrap();
    // During a run: a requested start observed as steer is a contradiction and stays steer.
    assert_eq!(
        mode_of(m.map("t", &accepted("in-2", "b")).unwrap()),
        SendMode::Steer
    );
    m.map("t", &run("run.finished", "")).unwrap();
    // A requested steer stays steer even on an idle thread.
    assert_eq!(
        mode_of(m.map("t", &accepted("in-3", "c")).unwrap()),
        SendMode::Steer
    );
}
