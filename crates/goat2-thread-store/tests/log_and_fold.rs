mod common;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

#[test]
fn a_late_item_after_its_run_finished_is_kept_but_does_not_replace_a_newer_answer() {
    // Background subagents can finish after their run (lane E R3): the host appends the item
    // with its origin run id after that run's run.finished.
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("late", "/w"))
        .unwrap();
    store.append(&t, full_run("r1", "i1", "first")).unwrap();
    let out = store.append(&t, full_run("r2", "i2", "second")).unwrap();
    let excerpt = out.card.latest_answer_excerpt.clone();
    assert!(excerpt.contains("second"), "{excerpt}");
    let items_before = replay(dir.path(), "t").1.counters.items;
    let out = store
        .append(&t, vec![answer("r1", "late", "late answer from r1")])
        .unwrap();
    assert_eq!(out.lines[0].event.type_tag(), "item.completed");
    assert_eq!(out.card.status, ThreadStatus::Idle);
    assert_eq!(
        out.card.latest_answer_excerpt, excerpt,
        "a late item replaced the newer answer"
    );
    let (card, fold) = replay(dir.path(), "t");
    assert_eq!(fold.counters.items, items_before + 1);
    assert_eq!(card.latest_answer_excerpt, excerpt);
    // A late r1 item while r3 runs (not yet accepted by the engine) leaves the excerpt alone and
    // is not evidence that r3 reached the engine: r3 still settles as unknown with a resend hold.
    store
        .append(&t, vec![input("i3", "third"), started("r3", &["i3"])])
        .unwrap();
    let out = store
        .append(&t, vec![answer("r1", "late2", "another late r1 answer")])
        .unwrap();
    assert_eq!(out.card.status, ThreadStatus::Running);
    assert_eq!(out.card.latest_answer_excerpt, excerpt);
    assert!(!out.fold.active_run_reached_engine);
    drop(store);
    let (store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    assert_eq!(report.settled[0].outcome, RunOutcome::KnownUnknown);
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.needs_you.unwrap().kind, RequestKind::Resend);
    assert_eq!(card.latest_answer_excerpt, excerpt);
}

#[test]
fn the_answer_on_the_card_has_no_mark_syntax_even_when_it_is_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("marks", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("i1", "go"), started("r1", &["i1"])])
        .unwrap();
    let text = format!(":mark[{}]{{rank=1 tone=good}}", "긴 결론 ".repeat(400));
    let notified = serde_json::from_value(
        serde_json::json!({"type": "user.notified", "runId": "r1", "kind": "result", "text": text}),
    )
    .unwrap();
    // A bot's result line replaces the excerpt of the same answer.
    for event in [answer("r1", "a1", &text), notified] {
        let out = store.append(&t, vec![event]).unwrap();
        let excerpt = &out.card.latest_answer_excerpt;
        assert!(excerpt.starts_with("긴 결론"), "{excerpt}");
        assert!(!excerpt.contains([':', '[', '{']), "{excerpt}");
    }
}

#[test]
fn append_assigns_seq_after_the_header_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let card = store
        .create_thread(Some(tid("t1")), created("first", "/w"))
        .unwrap();
    assert_eq!(card.applied_seq, 1);
    let out = store
        .append(&tid("t1"), vec![input("i1", "hi"), renamed("second")])
        .unwrap();
    assert_eq!(
        out.lines.iter().map(|l| l.seq).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(out.card.applied_seq, 3);
    let text = log_text(dir.path(), "t1");
    let mut lines = text.lines();
    let header: LogHeader = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(header.v, 1);
    assert_eq!(header.epoch, out.card.epoch);
    let seqs: Vec<u64> = lines
        .map(|l| serde_json::from_str::<LogLine>(l).unwrap().seq)
        .collect();
    assert_eq!(seqs, vec![1, 2, 3]);
}

#[test]
fn every_event_type_is_written_and_reencodes_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let parent = store
        .create_thread(Some(tid("p")), created("parent", "/w"))
        .unwrap();
    store
        .create_thread(Some(tid("c")), child_created("child", "p"))
        .unwrap();
    let p = tid("p");
    store
        .append(&p, vec![input("i1", "one"), input("i2", "two")])
        .unwrap();
    store
        .append(
            &p,
            vec![LogEvent::InputChanged(InputChanged {
                input_id: InputId::new("i2"),
                text: Some("two edited".into()),
                mode: None,
                cancelled: None,
                position: Some(0),
                starts_run: None,
            })],
        )
        .unwrap();
    store
        .append(
            &p,
            vec![
                started("r1", &["i1"]),
                accepted("r1"),
                delivered("i1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                LogEvent::InputSteering(InputSteering {
                    input_id: InputId::new("i2"),
                    run_id: RunId::new("r1"),
                }),
                delivered("i2", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
                LogEvent::InputSteerRead(InputSteerRead {
                    input_id: InputId::new("i2"),
                    run_id: RunId::new("r1"),
                }),
                request("q1", Some("r1"), RequestKind::Approval),
                resolved("q1", RequestOutcome::Accept),
                child_started("c"),
                answer("r1", "a1", "done"),
                child_reported("c", &parent.epoch),
                notified("result"),
                LogEvent::GoalUpdated(GoalUpdated {
                    goal: Some(ProviderGoal {
                        objective: "Ship".into(),
                        status: ProviderGoalStatus::Active,
                        tokens_used: Some(5),
                        token_budget: Some(None),
                        time_used_seconds: Some(2),
                        checks: None,
                        last_check: None,
                    }),
                }),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    // G16: the started thread, with nothing in flight, moves to another provider instance.
    let switched: LogEvent = serde_json::from_value(serde_json::json!({"type": "provider.switched",
        "contextHandoffId": "h1", "providerInstanceId": "claude",
        "modelSelection": {"instanceId": "claude", "model": "claude-opus"},
        "fromProviderInstanceId": "codex", "fromModelSelection": {"instanceId": "codex", "model": "gpt-test"},
        "strategy": "full_thread_summary"}))
    .unwrap();
    store.append(&p, vec![switched]).unwrap();
    // /clear (and a bot session reset) drops the native session, goal and handoff but keeps
    // the transcript: written at its own line version so older readers fence on it.
    let cleared = store
        .append(
            &p,
            vec![LogEvent::SessionCleared(SessionCleared {
                reason: SessionClearReason::UserClear,
                cleared_by: Some(Actor::User),
            })],
        )
        .unwrap();
    assert_eq!(cleared.card.goal, None);
    assert_eq!(cleared.card.engine_ref, None);
    assert_eq!(cleared.card.has_delivered_conversation, Some(false));
    let branched = store
        .append(
            &p,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("r1")),
                previous_head_run_id: Some(RunId::new("r1")),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();
    assert_eq!(
        branched.lines[0].v,
        goat2_contracts::limits::BRANCH_LINE_VERSION
    );
    // This thread's creation line has no recorded set, so it stays unknown until its history was
    // checked; then the set only grows, sorted.
    let data = |connectors: &[&str], history_checked| {
        let event = LogEvent::GoogleWorkspaceData(goat2_contracts::GoogleWorkspaceData {
            connectors: connectors.iter().map(|c| (*c).to_owned()).collect(),
            history_checked,
            ..Default::default()
        });
        store.append(&p, vec![event]).unwrap();
        store.fold(&p).unwrap().unwrap().google_workspace_connectors
    };
    assert_eq!(data(&["google-drive"], false), None);
    assert_eq!(
        data(&["google-drive"], true),
        Some(vec!["google-drive".to_owned()])
    );
    assert_eq!(
        data(&["gmail", "google-drive"], false),
        Some(vec!["gmail".to_owned(), "google-drive".to_owned()])
    );
    // A person takes one off. Data that comes in later marks the thread again.
    let clear = LogEvent::GoogleWorkspaceData(goat2_contracts::GoogleWorkspaceData {
        cleared: vec!["google-drive".into()],
        ..Default::default()
    });
    let scrubbed = LogEvent::SecretScrubbed(Default::default());
    store.append(&p, vec![clear, scrubbed]).unwrap();
    let held = || store.fold(&p).unwrap().unwrap().google_workspace_connectors;
    assert_eq!(held(), Some(vec!["gmail".to_owned()]));
    assert_eq!(
        data(&["google-drive"], false),
        Some(vec!["gmail".to_owned(), "google-drive".to_owned()])
    );
    // Lists sort and page by this time, and looking through an old thread is not activity in it.
    assert_eq!(
        store.card(&p).unwrap().unwrap().updated_at,
        branched.card.updated_at
    );
    store.append(&p, vec![renamed("renamed")]).unwrap();
    let text = log_text(dir.path(), "p");
    let mut tags = std::collections::BTreeSet::new();
    for raw in text.lines().skip(1) {
        let line: LogLine = serde_json::from_str(raw).unwrap();
        tags.insert(line.event.type_tag());
        assert_eq!(
            serde_json::to_string(&line).unwrap(),
            raw,
            "re-encode differs"
        );
    }
    assert_eq!(tags.len(), LogEvent::TYPE_TAGS.len(), "{tags:?}");
}

#[test]
fn branch_switched_fences_v5_and_tracks_carryover_delivery_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("branch-t");
    store
        .create_thread(Some(t.clone()), created("branch", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input_mode("in1", "first turn", InputMode::Steer),
                started("r1", &["in1"]),
                delivered("in1", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let sw = store
        .append(
            &t,
            vec![LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: Some(RunId::new("r1")),
                previous_head_run_id: Some(RunId::new("r1")),
                rewound_before_run_id: Some(RunId::new("r2")),
                execution_mode: BranchExecutionMode::ContextCarryover,
                engine_ref: None,
                restored_checkpoint_turn: None,
            }))],
        )
        .unwrap();
    assert_eq!(sw.lines[0].v, goat2_contracts::limits::BRANCH_LINE_VERSION);
    let fold = store.fold(&t).unwrap().unwrap();
    assert!(
        fold.branch_state
            .as_ref()
            .and_then(|b| b.pending_carryover.as_ref())
            .is_some()
    );
    // Goal-only RunAccepted or declined start must NOT consume pending carryover.
    store
        .append(
            &t,
            vec![
                input_mode("in2", "retry", InputMode::Steer),
                started("r2", &["in2"]),
                accepted("r2"),
                delivered("in2", "r2", DeliveredAs::Turn, DeliveryOutcome::Declined),
                finished("r2", RunOutcome::Failed),
            ],
        )
        .unwrap();
    assert!(
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .branch_state
            .as_ref()
            .and_then(|b| b.pending_carryover.as_ref())
            .is_some(),
        "declined start must preserve pending carryover"
    );
    // Reopen from disk: card v4 + pending carryover must survive restart.
    drop(store);
    let card_json: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.path().join("threads/branch-t/card.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        card_json["v"],
        serde_json::json!(goat2_contracts::limits::CARD_FILE_BRANCH_VERSION)
    );
    let (store, _) = open(dir.path());
    assert!(
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .branch_state
            .as_ref()
            .and_then(|b| b.pending_carryover.as_ref())
            .is_some(),
        "pending carryover must survive store reopen"
    );
    // Confirmed ordinary turn delivery clears pending carryover.
    store
        .append(
            &t,
            vec![
                input_mode("in3", "real turn", InputMode::Steer),
                started("r3", &["in3"]),
                delivered("in3", "r3", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                finished("r3", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let after = store.fold(&t).unwrap().unwrap();
    let bs = after.branch_state.unwrap();
    assert_eq!(bs.pending_carryover, None);
    assert_eq!(bs.active_head_run_id, Some(RunId::new("r3")));
}

#[test]
fn status_follows_the_precedence_order() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    let status = |s: &goat2_thread_store::Store| s.card(&t).unwrap().unwrap().status;
    assert_eq!(status(&store), ThreadStatus::Idle);
    store.append(&t, vec![input("i1", "x")]).unwrap();
    assert_eq!(status(&store), ThreadStatus::Queued);
    store.append(&t, vec![started("r1", &["i1"])]).unwrap();
    assert_eq!(status(&store), ThreadStatus::Running);
    store
        .append(&t, vec![request("q", Some("r1"), RequestKind::Question)])
        .unwrap();
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.status, ThreadStatus::NeedsYou);
    assert_eq!(card.needs_you.unwrap().kind, RequestKind::Question);
    store
        .append(&t, vec![resolved("q", RequestOutcome::Answered)])
        .unwrap();
    assert_eq!(status(&store), ThreadStatus::Running);
    store
        .append(&t, vec![accepted("r1"), finished("r1", RunOutcome::Failed)])
        .unwrap();
    assert_eq!(status(&store), ThreadStatus::Failed);
    store.append(&t, vec![input("i2", "again")]).unwrap();
    assert_eq!(status(&store), ThreadStatus::Queued);
    store
        .append(
            &t,
            vec![
                started("r2", &["i2"]),
                delivered("i2", "r2", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                finished("r2", RunOutcome::Completed),
            ],
        )
        .unwrap();
    assert_eq!(status(&store), ThreadStatus::Idle);
    let (replayed, _) = replay(dir.path(), "t");
    assert!(same_card(&store.card(&t).unwrap().unwrap(), &replayed));
}

#[test]
fn delivery_rules_keep_each_input_in_exactly_one_place() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("d", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("a", "a"), input("b", "b"), input("c", "c")])
        .unwrap();
    // a: accepted as a turn, b: steer declined (stays queued), c: steer delivery unknown (held).
    let out = store
        .append(
            &t,
            vec![
                started("r1", &["a"]),
                delivered("a", "r1", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                delivered("b", "r1", DeliveredAs::Steer, DeliveryOutcome::Declined),
                delivered("c", "r1", DeliveredAs::Steer, DeliveryOutcome::KnownUnknown),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let fold = &replay(dir.path(), "t").1;
    let queued: Vec<&str> = fold
        .queued_inputs
        .iter()
        .map(|q| q.input_id.as_str())
        .collect();
    assert_eq!(queued, vec!["b"]);
    assert_eq!(fold.held_inputs.len(), 1);
    assert_eq!(fold.held_inputs[0].request_id.as_str(), "resend:r1");
    assert_eq!(fold.held_inputs[0].inputs[0].input_id.as_str(), "c");
    assert_eq!(out.card.status, ThreadStatus::NeedsYou);
    assert_eq!(
        out.card.needs_you.as_ref().unwrap().kind,
        RequestKind::Resend
    );
    // Resend puts the held input back at the front of the queue.
    let out = store
        .append(&t, vec![resolved("resend:r1", RequestOutcome::Resend)])
        .unwrap();
    let fold = replay(dir.path(), "t").1;
    let queued: Vec<&str> = fold
        .queued_inputs
        .iter()
        .map(|q| q.input_id.as_str())
        .collect();
    assert_eq!(queued, vec!["c", "b"]);
    assert!(fold.held_inputs.is_empty());
    assert_eq!(out.card.status, ThreadStatus::Queued);
    // A run that never reached the engine and ends unknown holds its inputs; dropping discards them.
    store
        .append(
            &t,
            vec![
                started("r2", &["c"]),
                finished("r2", RunOutcome::KnownUnknown),
            ],
        )
        .unwrap();
    let fold = replay(dir.path(), "t").1;
    assert_eq!(fold.held_inputs[0].inputs[0].input_id.as_str(), "c");
    assert_eq!(
        fold.queued_inputs
            .iter()
            .map(|q| q.input_id.as_str())
            .collect::<Vec<_>>(),
        vec!["b"]
    );
    store
        .append(&t, vec![resolved("resend:r2", RequestOutcome::Dropped)])
        .unwrap();
    let fold = replay(dir.path(), "t").1;
    assert!(fold.held_inputs.is_empty());
    assert_eq!(fold.queued_inputs.len(), 1);
}

#[test]
fn only_turn_deliveries_count_as_reaching_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("e", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("i1", "x"),
                input("s1", "steer"),
                started("r1", &["i1"]),
                delivered("s1", "r1", DeliveredAs::Steer, DeliveryOutcome::Accepted),
            ],
        )
        .unwrap();
    assert!(!replay(dir.path(), "t").1.active_run_reached_engine);
    store
        .append(
            &t,
            vec![delivered(
                "i1",
                "r1",
                DeliveredAs::Turn,
                DeliveryOutcome::Accepted,
            )],
        )
        .unwrap();
    assert!(replay(dir.path(), "t").1.active_run_reached_engine);
}

#[test]
fn child_starts_are_checked_and_counted_once_while_running() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let p = tid("p");
    let parent = store
        .create_thread(Some(p.clone()), created("p", "/w"))
        .unwrap();
    store
        .create_thread(Some(tid("c1")), child_created("c1", "p"))
        .unwrap();
    store
        .create_thread(Some(tid("other")), created("o", "/w"))
        .unwrap();
    store.append(&p, vec![child_started("c1")]).unwrap();
    assert!(matches!(
        store.append(&p, vec![child_started("c1")]),
        Err(StoreError::InvalidEvent(_))
    ));
    assert!(matches!(
        store.append(&p, vec![child_started("other")]),
        Err(StoreError::InvalidEvent(_))
    ));
    assert!(matches!(
        store.append(&p, vec![child_started("missing")]),
        Err(StoreError::InvalidEvent(_))
    ));
    let card = store
        .append(&p, vec![child_reported("c1", &parent.epoch)])
        .unwrap()
        .card;
    // The card counts the local child thread itself (it has no active run), not the parent's
    // child.* lines (lane C C5-6).
    assert_eq!((card.children.running, card.children.total), (0, 1));
    // A second start of a reported child is still accepted into the parent's record (the host's
    // bug if it happens), but it no longer double-counts on the card.
    let card = store.append(&p, vec![child_started("c1")]).unwrap().card;
    assert_eq!((card.children.running, card.children.total), (0, 1));
    assert_eq!(store.fold(&p).unwrap().unwrap().running_child_ids.len(), 1);
}

#[test]
fn run_finished_is_followed_by_a_checkpoint_of_the_folded_state() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("c", "/w"))
        .unwrap();
    let out = store.append(&t, full_run("r1", "i1", "hello")).unwrap();
    let last = out.lines.last().unwrap();
    let LogEvent::Checkpoint(cp) = &last.event else {
        panic!("last line is {}", last.event.type_tag())
    };
    assert_eq!(cp.card.applied_seq, last.seq);
    let (card, fold) = replay(dir.path(), "t");
    assert_eq!(cp.fold, fold);
    assert!(same_card(&cp.card, &card));
    assert_eq!(card.latest_answer_excerpt, "answer to hello");
}

#[test]
fn unknown_event_types_are_skipped_and_newer_versions_stop_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("u", "/w"))
            .unwrap();
        store.append(&t, vec![renamed("before")]).unwrap();
    }
    append_raw(
        dir.path(),
        "t",
        br#"{"v":1,"seq":3,"at":"2026-11-28T10:00:00Z","type":"future.event","x":1}
"#,
    );
    {
        let (store, _) = open(dir.path());
        let card = store.append(&t, vec![renamed("after")]).unwrap().card;
        assert_eq!(card.applied_seq, 4);
        assert_eq!(card.title, "after");
        let read = store.read(&t, None).unwrap();
        assert!(
            read.lines.iter().all(|l| l.seq != 3),
            "skipped line is not a LogLine"
        );
        let raw = store.read_raw(&t, 2, 10).unwrap();
        assert!(raw[0].contains("future.event"));
    }
    append_raw(
        dir.path(),
        "t",
        br#"{"v":2,"seq":5,"at":"2026-11-28T10:00:00Z","type":"thread.changed"}
"#,
    );
    let (store, _) = open(dir.path());
    assert!(matches!(
        store.append(&t, vec![renamed("x")]),
        Err(StoreError::UnsupportedEvent { seq: 5, v: 2, .. })
    ));
    assert!(matches!(
        store.read(&t, None),
        Err(StoreError::UnsupportedEvent { .. })
    ));
    assert_eq!(store.read_raw(&t, 4, 10).unwrap().len(), 1);
}

#[test]
fn oversized_input_text_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("big", "/w"))
        .unwrap();
    let big = "x".repeat(BLOB_THRESHOLD_BYTES + 1);
    assert!(matches!(
        store.append(&t, vec![input("i1", &big)]),
        Err(StoreError::PayloadTooLarge(_))
    ));
    assert_eq!(store.card(&t).unwrap().unwrap().applied_seq, 1);
}

#[test]
fn invalid_thread_ids_and_duplicates_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    for bad in ["", ".hidden", "a/b", "../x", "mcp:x"] {
        assert!(matches!(
            store.create_thread(Some(tid(bad)), created("x", "/w")),
            Err(StoreError::InvalidThreadId(_))
        ));
    }
    store
        .create_thread(Some(tid("ok")), created("x", "/w"))
        .unwrap();
    assert!(matches!(
        store.create_thread(Some(tid("ok")), created("x", "/w")),
        Err(StoreError::ThreadExists(_))
    ));
}

/// fuck-powershell case reserved-dos-device-names: a thread id is a folder name, and on Windows a
/// folder named CON or nul.x opens a device instead. Thread folders move between hosts, so such
/// an id is refused on every platform; near names stay valid.
#[test]
fn thread_ids_naming_a_dos_device_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    for bad in [
        "CON",
        "con",
        "Nul",
        "aux.txt",
        "COM1",
        "lpt9",
        "PRN.",
        "nul.tar.gz",
    ] {
        assert!(
            matches!(
                store.create_thread(Some(tid(bad)), created("x", "/w")),
                Err(StoreError::InvalidThreadId(_))
            ),
            "{bad}"
        );
        assert!(!dir.path().join("threads").join(bad).exists(), "{bad}");
    }
    for ok in ["console", "COM10", "CON1", "nullable", "lpt0"] {
        store
            .create_thread(Some(tid(ok)), created("x", "/w"))
            .unwrap();
    }
}

#[test]
fn open_asks_counts_requests_for_a_person_and_not_resend_holds() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    let card = store
        .create_thread(Some(t.clone()), created("asks", "/w"))
        .unwrap();
    assert_eq!(card.open_asks, 0);
    assert!(!card.unread);
    let out = store
        .append(
            &t,
            vec![
                input("i1", "x"),
                started("r1", &["i1"]),
                accepted("r1"),
                request("q1", Some("r1"), RequestKind::Approval),
                request("q2", Some("r1"), RequestKind::Question),
            ],
        )
        .unwrap();
    assert_eq!(out.card.open_asks, 2);
    let out = store
        .append(&t, vec![resolved("q1", RequestOutcome::Accept)])
        .unwrap();
    assert_eq!(out.card.open_asks, 1);
    // A run that ends unknown opens the store's own resend hold: it blocks the thread
    // (needs_you) but is not a question for a person.
    let out = store
        .append(
            &t,
            vec![
                resolved("q2", RequestOutcome::Answered),
                finished("r1", RunOutcome::Completed),
                input("i2", "y"),
                started("r2", &["i2"]),
                finished("r2", RunOutcome::KnownUnknown),
            ],
        )
        .unwrap();
    assert_eq!(out.card.status, ThreadStatus::NeedsYou);
    assert_eq!(out.card.open_asks, 0);
    // The count survives a restart and matches a full replay of the log.
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.card(&t).unwrap().unwrap().open_asks, 0);
    assert_eq!(replay(dir.path(), "t").0.open_asks, 0);
}

#[test]
fn usage_fold_agrees_with_replay_and_checkpoint_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("usage");
    store
        .create_thread(Some(id.clone()), created("usage", "/w"))
        .unwrap();
    let usage: Box<ThreadTokenUsageSnapshot> =
        Box::new(serde_json::from_value(serde_json::json!({"usedTokens": 23})).unwrap());
    let mut run = full_run("r1", "i1", "one");
    if let LogEvent::RunFinished(end) = run.last_mut().unwrap() {
        end.token_usage = Some(usage.clone());
    } else {
        panic!("expected run finished");
    }
    let first = store.append(&id, run).unwrap();
    assert_eq!(first.card.context_usage, Some(usage.clone()));
    let second = store.append(&id, full_run("r2", "i2", "two")).unwrap();
    assert_eq!(second.card.context_usage, Some(usage.clone()));
    assert_eq!(
        replay(dir.path(), "usage").0.context_usage,
        Some(usage.clone())
    );
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.card(&id).unwrap().unwrap().context_usage, Some(usage));
}

#[test]
fn an_input_admitted_to_start_is_starting_until_its_run_starts_or_the_host_withdraws_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("s");
    store
        .create_thread(Some(t.clone()), created("starting", "/w"))
        .unwrap();
    let starting = |id: &str| {
        let LogEvent::InputAccepted(mut a) = input(id, id) else {
            unreachable!()
        };
        a.starts_run = true;
        LogEvent::InputAccepted(a)
    };
    let withdraw = |id: &str| {
        LogEvent::InputChanged(InputChanged {
            input_id: InputId::new(id),
            text: None,
            mode: None,
            cancelled: None,
            position: None,
            starts_run: Some(false),
        })
    };
    let ids = |store: &goat2_thread_store::Store| -> Vec<String> {
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .starting_input_ids
            .iter()
            .map(|i| i.to_string())
            .collect()
    };
    // A plain accept stays queued; one admitted to start is starting and still queued.
    store
        .append(&t, vec![input("q", "q"), starting("a")])
        .unwrap();
    assert_eq!(ids(&store), ["a"]);
    assert_eq!(store.fold(&t).unwrap().unwrap().queued_inputs.len(), 2);
    // The run that carries it ends the starting state.
    store.append(&t, vec![started("r1", &["a"])]).unwrap();
    assert!(ids(&store).is_empty());
    store
        .append(&t, vec![finished("r1", RunOutcome::Completed)])
        .unwrap();
    // Withdrawn (a Stop in the start window): queued again, no longer starting.
    store.append(&t, vec![starting("b")]).unwrap();
    assert_eq!(ids(&store), ["b"]);
    store.append(&t, vec![withdraw("b")]).unwrap();
    assert!(ids(&store).is_empty());
    assert!(
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == "b")
    );
    // Cancelled while starting.
    store.append(&t, vec![starting("c")]).unwrap();
    let mut cancel = withdraw("c");
    if let LogEvent::InputChanged(e) = &mut cancel {
        e.starts_run = None;
        e.cancelled = Some(true);
    }
    store.append(&t, vec![cancel]).unwrap();
    assert!(ids(&store).is_empty());
    // A replay folds the same; the line keeps the flag, the field is omitted when false.
    assert_eq!(replay(dir.path(), "s").1, store.fold(&t).unwrap().unwrap());
    let text = log_text(dir.path(), "s");
    assert_eq!(text.matches("\"startsRun\":true").count(), 3, "{text}");
    assert_eq!(text.matches("\"startsRun\":false").count(), 1, "{text}");
}

#[test]
fn fork_creation_initializes_card_and_survives_reload() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let mut creation = created("fork", "/repo");
    creation.forked_from = Some(ForkedFrom {
        thread_id: tid("source"),
        epoch: Some(Epoch::new("source-epoch")),
        seq: 3,
        run_id: Some(RunId::new("run")),
    });
    creation.engine_ref = Some(EngineRef {
        driver: EngineDriver::Codex,
        id: "native".into(),
    });
    creation.workspace = Some(
        serde_json::from_value(serde_json::json!({
            "mode":"local", "root":"/repo", "worktreePath":null, "branch":null,
            "baseRef":null, "managed":false, "preparation":null
        }))
        .unwrap(),
    );
    creation.client_request_id = Some("request".into());
    creation.request_hash = Some("a".repeat(64));
    let card = store
        .create_thread(Some(tid("fork")), creation.clone())
        .unwrap();
    assert_eq!(card.forked_from, creation.forked_from);
    assert_eq!(card.engine_ref, creation.engine_ref);
    assert_eq!(card.workspace, creation.workspace);
    drop(store);
    let (store, _) = open(dir.path());
    let card = store.card(&tid("fork")).unwrap().unwrap();
    assert_eq!(card.forked_from, creation.forked_from);
    assert_eq!(card.engine_ref, creation.engine_ref);
    assert_eq!(card.workspace, creation.workspace);
    let log = log_text(dir.path(), "fork");
    assert!(log.contains("\"clientRequestId\":\"request\""));
    assert!(log.contains(&format!("\"requestHash\":\"{}\"", "a".repeat(64))));
}

#[test]
fn launched_by_folds_and_survives_index_rebuild_replay_and_compaction() {
    use goat2_thread_store::{IndexOutcome, Store, StoreOptions};

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        compact_bytes: 8 * 1024,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let id = tid("launched");
    let expected = LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse("thr_launcher").unwrap(),
        environment_id: Some(ProjectText::parse("peer-a").unwrap()),
        environment_label: Some("Mac Studio".into()),
        thread_title: Some("Launcher Thread".into()),
        via: Some(LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    };
    let mut creation = created("Launched Child", "/repo");
    creation.launched_by = Some(expected.clone());
    let card = store.create_thread(Some(id.clone()), creation).unwrap();
    assert_eq!(card.launched_by.as_ref(), Some(&expected));
    assert_eq!(card.parent, None);

    // Persisted in both goat.jsonl and card.json.
    let log = log_text(dir.path(), "launched");
    assert!(log.contains("\"launchedBy\""));
    let card_json = std::fs::read_to_string(dir.path().join("threads/launched/card.json")).unwrap();
    assert!(card_json.contains("\"launchedBy\""));

    // Delete cards.sqlite and reopen -> index rebuild preserves launched_by.
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let p = dir.path().join(format!("cards.sqlite{suffix}"));
        let _ = std::fs::remove_file(p);
    }
    let (store, report) = Store::open(dir.path(), opts.clone()).unwrap();
    assert!(matches!(report.index, IndexOutcome::Rebuilt { .. }));
    let rebuilt_card = store.card(&id).unwrap().unwrap();
    assert_eq!(rebuilt_card.launched_by.as_ref(), Some(&expected));
    assert_eq!(rebuilt_card.parent, None);

    // Delete both cards.sqlite and card.json -> full log replay preserves launched_by.
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.path().join(format!("cards.sqlite{suffix}")));
    }
    std::fs::remove_file(dir.path().join("threads/launched/card.json")).unwrap();
    let (store, report) = Store::open(dir.path(), opts.clone()).unwrap();
    assert!(matches!(report.index, IndexOutcome::Rebuilt { .. }));
    let replayed_card = store.card(&id).unwrap().unwrap();
    assert_eq!(replayed_card.launched_by.as_ref(), Some(&expected));

    // Trigger checkpoint compaction so thread.created moves into a sealed segment and hot log starts
    // with a checkpoint carrying the folded ThreadCard.
    for n in 0..20 {
        store
            .append(
                &id,
                full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900)),
            )
            .unwrap();
    }
    let segments: Vec<String> = std::fs::read_dir(dir.path().join("threads/launched"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".jsonl.zst"))
        .collect();
    assert!(
        !segments.is_empty(),
        "expected compaction to seal at least one segment"
    );
    let hot = log_text(dir.path(), "launched");
    let first_hot: LogLine = serde_json::from_str(hot.lines().nth(1).unwrap()).unwrap();
    assert_eq!(
        first_hot.event.type_tag(),
        "checkpoint",
        "hot log should start with a checkpoint after compaction"
    );
    match &first_hot.event {
        LogEvent::Checkpoint(cp) => {
            assert_eq!(cp.card.launched_by.as_ref(), Some(&expected));
        }
        other => panic!("expected Checkpoint, got {other:?}"),
    }

    // Reopen after deleting both cards.sqlite and card.json on the compacted log.
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.path().join(format!("cards.sqlite{suffix}")));
    }
    std::fs::remove_file(dir.path().join("threads/launched/card.json")).unwrap();
    let (store, _) = Store::open(dir.path(), opts).unwrap();
    let compacted_card = store.card(&id).unwrap().unwrap();
    assert_eq!(compacted_card.launched_by.as_ref(), Some(&expected));
    assert_eq!(compacted_card.parent, None);
}

#[test]
fn backfill_launched_by_persists_emits_card_update_and_skips_children_and_existing() {
    use goat2_thread_store::{CardUpdate, Store, StoreOptions};

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions::default();
    let (store, _) = Store::open(dir.path(), opts.clone()).unwrap();

    let legacy_id = tid("legacy_top");
    let legacy_card = store
        .create_thread(Some(legacy_id.clone()), created("Legacy Top", "/repo"))
        .unwrap();
    assert_eq!(legacy_card.launched_by, None);
    let seq_before = legacy_card.applied_seq;

    let child_id = tid("worker_child");
    store
        .create_thread(
            Some(child_id.clone()),
            child_created("Worker Child", "legacy_top"),
        )
        .unwrap();

    let existing_id = tid("already_set");
    let original_lineage = LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse("thr_original").unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: Some("Original".into()),
        via: Some(LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    };
    let mut existing_created = created("Already Set", "/repo");
    existing_created.launched_by = Some(original_lineage.clone());
    store
        .create_thread(Some(existing_id.clone()), existing_created)
        .unwrap();

    let (_initial, rx) = store.subscribe_cards(None);

    let backfilled = LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse("thr_launcher").unwrap(),
        environment_id: Some(ProjectText::parse("peer-origin").unwrap()),
        environment_label: Some("Origin Mac".into()),
        thread_title: Some("Launcher".into()),
        via: Some(LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    };

    // 1. Legacy top-level card gets backfilled, emits CardUpdate::Changed, keeps applied_seq.
    let updated = store
        .backfill_launched_by(&legacy_id, backfilled.clone())
        .unwrap()
        .expect("legacy card should be backfilled");
    assert_eq!(updated.launched_by.as_ref(), Some(&backfilled));
    assert_eq!(updated.applied_seq, seq_before);
    assert!(updated.card_seq > legacy_card.card_seq);
    match rx.try_recv().expect("expected CardUpdate::Changed") {
        CardUpdate::Changed(card) => {
            assert_eq!(card.id, legacy_id);
            assert_eq!(card.launched_by.as_ref(), Some(&backfilled));
            assert_eq!(card.card_seq, updated.card_seq);
        }
        other => panic!("expected CardUpdate::Changed, got {other:?}"),
    }

    // 2. Worker child (`parent: Some`) is skipped.
    assert_eq!(
        store
            .backfill_launched_by(&child_id, backfilled.clone())
            .unwrap(),
        None
    );
    assert_eq!(store.card(&child_id).unwrap().unwrap().launched_by, None);

    // 3. Thread with existing `launched_by` is skipped and retains original lineage.
    assert_eq!(
        store
            .backfill_launched_by(&existing_id, backfilled.clone())
            .unwrap(),
        None
    );
    assert_eq!(
        store.card(&existing_id).unwrap().unwrap().launched_by,
        Some(original_lineage)
    );

    // 4. Persists across Store close & reopen (both cards.sqlite and card.json).
    drop(store);
    let (reopened, _) = Store::open(dir.path(), opts).unwrap();
    let persisted = reopened.card(&legacy_id).unwrap().unwrap();
    assert_eq!(persisted.launched_by.as_ref(), Some(&backfilled));
    assert_eq!(persisted.applied_seq, seq_before);
}

#[test]
fn update_repository_metadata_persists_without_bumping_seq_and_survives_reopen_and_replay() {
    use goat2_thread_store::{Store, StoreOptions};

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        fsync: false,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let id = tid("repo_meta");
    let created = store
        .create_thread(Some(id.clone()), created("Repo meta", "/Users/dev/goat"))
        .unwrap();
    let seq_before = created.applied_seq;
    let updated_before = created.updated_at.clone();
    let sha = "0123456789abcdef0123456789abcdef01234567".to_owned();
    let checkout = CardCheckout {
        main_root: Some("/Users/dev/goat".into()),
    };

    assert!(
        store
            .update_repository_metadata(
                &id,
                Some("github.com/goat-si/goat".into()),
                Some(sha.clone()),
                Some(checkout.clone()),
            )
            .unwrap()
    );
    // Identical write is a no-op.
    assert!(
        !store
            .update_repository_metadata(
                &id,
                Some("github.com/goat-si/goat".into()),
                Some(sha.clone()),
                Some(checkout.clone()),
            )
            .unwrap()
    );
    let after = store.card(&id).unwrap().unwrap();
    assert_eq!(after.applied_seq, seq_before);
    assert_eq!(after.updated_at, updated_before);
    assert_eq!(
        after.repository_key.as_deref(),
        Some("github.com/goat-si/goat")
    );
    assert_eq!(after.root_commit_sha.as_deref(), Some(sha.as_str()));
    assert_eq!(after.checkout.as_ref(), Some(&checkout));

    // Close & reopen: survives via card.json + SQLite index.
    drop(store);
    let (reopened, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let persisted = reopened.card(&id).unwrap().unwrap();
    assert_eq!(
        persisted.repository_key.as_deref(),
        Some("github.com/goat-si/goat")
    );
    assert_eq!(persisted.root_commit_sha.as_deref(), Some(sha.as_str()));
    assert_eq!(persisted.checkout.as_ref(), Some(&checkout));

    // Delete SQLite index to force recovery from card.json + log: identity still survives!
    drop(reopened);
    let _ = std::fs::remove_file(dir.path().join("cards.sqlite"));
    let _ = std::fs::remove_file(dir.path().join("cards.sqlite-wal"));
    let _ = std::fs::remove_file(dir.path().join("cards.sqlite-shm"));
    let (recovered, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let after_recovery = recovered.card(&id).unwrap().unwrap();
    assert_eq!(
        after_recovery.repository_key.as_deref(),
        Some("github.com/goat-si/goat")
    );
    assert_eq!(
        after_recovery.root_commit_sha.as_deref(),
        Some(sha.as_str())
    );
    assert_eq!(after_recovery.checkout.as_ref(), Some(&checkout));

    // Newer non-log generation (e.g. folder reused as non-Git) must survive replay over older checkpoints.
    assert!(
        recovered
            .update_repository_metadata(&id, None, None, Some(CardCheckout { main_root: None }),)
            .unwrap()
    );
    drop(recovered);
    let _ = std::fs::remove_file(dir.path().join("cards.sqlite"));
    let (reopened_non_git, _) = Store::open(dir.path(), opts).unwrap();
    let non_git = reopened_non_git.card(&id).unwrap().unwrap();
    assert_eq!(non_git.repository_key, None);
    assert_eq!(non_git.root_commit_sha, None);
    assert_eq!(non_git.checkout, Some(CardCheckout { main_root: None }));
}

#[test]
fn bot_work_kind_folds_and_survives_index_rebuild_replay_and_compaction() {
    use goat2_thread_store::{Store, StoreOptions};

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        compact_bytes: 8 * 1024,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let coding = tid("bot_coding");
    let general = tid("bot_general");
    let legacy = tid("legacy");
    for (id, kind) in [
        (&coding, Some(BotWorkKind::Coding)),
        (&general, Some(BotWorkKind::General)),
        (&legacy, None),
    ] {
        let mut creation = created("Bot work", "/repo");
        creation.bot_id = Some(BotId::new("bot-1"));
        creation.bot_work_kind = kind.clone();
        let card = store.create_thread(Some(id.clone()), creation).unwrap();
        assert_eq!(card.bot_work_kind, kind, "{id}");
    }
    let card_json =
        std::fs::read_to_string(dir.path().join("threads/bot_coding/card.json")).unwrap();
    assert!(card_json.contains("\"botWorkKind\":\"coding\""));
    let legacy_json = std::fs::read_to_string(dir.path().join("threads/legacy/card.json")).unwrap();
    assert!(!legacy_json.contains("botWorkKind"));

    let reopen = |store: Store, drop_card_json: bool| {
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(dir.path().join(format!("cards.sqlite{suffix}")));
        }
        if drop_card_json {
            // A replay rewrites card.json only for a thread that changes, so one may be gone.
            for id in ["bot_coding", "bot_general", "legacy"] {
                let _ = std::fs::remove_file(dir.path().join(format!("threads/{id}/card.json")));
            }
        }
        Store::open(dir.path(), opts.clone()).unwrap().0
    };
    let kinds = |store: &Store| {
        [&coding, &general, &legacy].map(|id| store.card(id).unwrap().unwrap().bot_work_kind)
    };
    let expected = [Some(BotWorkKind::Coding), Some(BotWorkKind::General), None];

    // Index rebuild from card.json, then a full replay of goat.jsonl.
    let store = reopen(store, false);
    assert_eq!(kinds(&store), expected);
    let store = reopen(store, true);
    assert_eq!(kinds(&store), expected);

    // Compaction moves thread.created into a sealed segment; the checkpoint carries the kind.
    for n in 0..20 {
        store
            .append(
                &coding,
                full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900)),
            )
            .unwrap();
    }
    let hot = log_text(dir.path(), "bot_coding");
    let first_hot: LogLine = serde_json::from_str(hot.lines().nth(1).unwrap()).unwrap();
    match &first_hot.event {
        LogEvent::Checkpoint(cp) => assert_eq!(cp.card.bot_work_kind, Some(BotWorkKind::Coding)),
        other => panic!("expected Checkpoint, got {other:?}"),
    }
    let store = reopen(store, true);
    assert_eq!(kinds(&store), expected);
}

const LEAKED_DIRECTIVE: &str = "::browser-complete{title=\"Checked browser availability only\"}";

fn phased(id: &str, phase: Option<&str>, text: &str) -> LogEvent {
    let mut body = serde_json::json!({
        "type": "assistant_message", "messageId": format!("m-{id}"), "text": text, "streaming": false,
    });
    if let Some(phase) = phase {
        body["phase"] = phase.into();
    }
    item("r1", id, body)
}

/// Production run_56738d69, seq 11046: a bot's working notes replaced its last answer on the card.
#[test]
fn a_bots_working_notes_never_replace_the_answer_on_its_card() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("bot");
    let mut bot = created("GOAT", "/w");
    bot.kind = ThreadKind::Bot;
    store.create_thread(Some(t.clone()), bot).unwrap();
    store
        .append(&t, vec![input("i1", "go"), started("r1", &["i1"])])
        .unwrap();
    let excerpt = |event| {
        let out = store.append(&t, vec![event]).unwrap();
        out.card.latest_answer_excerpt.clone()
    };
    assert_eq!(excerpt(phased("a1", None, "Three cafes.")), "Three cafes.");
    for (id, phase, text) in [
        ("c1", Some("commentary"), LEAKED_DIRECTIVE),
        (
            "c2",
            Some("commentary"),
            "Reading the readable journal for the remaining window.",
        ),
        ("c3", Some("partial_answer"), "Three ca"),
        ("c4", None, LEAKED_DIRECTIVE),
    ] {
        assert_eq!(excerpt(phased(id, phase, text)), "Three cafes.", "{text}");
    }
    let mixed = format!("With parking.\n{LEAKED_DIRECTIVE}");
    assert_eq!(
        excerpt(phased("a2", Some("final_answer"), &mixed)),
        "With parking."
    );
    assert_eq!(
        excerpt(notified(&format!("{LEAKED_DIRECTIVE}\nSent."))),
        "Sent."
    );
    let (card, _) = replay(dir.path(), "bot");
    assert_eq!(card.latest_answer_excerpt, "Sent.");
}

#[test]
fn a_coding_threads_card_still_follows_its_commentary() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("work", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("i1", "go"), started("r1", &["i1"])])
        .unwrap();
    let out = store
        .append(
            &t,
            vec![phased("c1", Some("commentary"), "Reading the log.")],
        )
        .unwrap();
    assert_eq!(out.card.latest_answer_excerpt, "Reading the log.");
}
