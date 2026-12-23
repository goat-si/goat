mod common;
use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

#[test]
fn interaction_mode_replays_and_rejects_unknown_writes() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("mode");
    {
        let (store, _) = open(dir.path());
        let mut invalid_created = created("unknown", "/w");
        invalid_created.engine.interaction_mode =
            Some(ProviderInteractionMode::Unknown("future".into()));
        assert!(
            matches!(store.create_thread(Some(tid("invalid")), invalid_created), Err(StoreError::InvalidEvent(ref field)) if field.contains("interactionMode"))
        );
        let mut initial = created("mode", "/w");
        initial.engine.interaction_mode = Some(ProviderInteractionMode::Default);
        store.create_thread(Some(t.clone()), initial).unwrap();
        store
            .append(
                &t,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    interaction_mode: Some(ProviderInteractionMode::Plan),
                    ..Default::default()
                }))],
            )
            .unwrap();
        let bad = LogEvent::ThreadChanged(Box::new(ThreadChanged {
            interaction_mode: Some(ProviderInteractionMode::Unknown("future".into())),
            ..Default::default()
        }));
        assert!(matches!(
            store.append(&t, vec![bad]),
            Err(StoreError::InvalidEvent(_))
        ));
        let mut bad_card = store.card(&t).unwrap().unwrap();
        bad_card.engine.interaction_mode = Some(ProviderInteractionMode::Unknown("future".into()));
        let bad_checkpoint = LogEvent::Checkpoint(Box::new(Checkpoint {
            card: bad_card,
            fold: store.fold(&t).unwrap().unwrap(),
        }));
        let bad_checkpoint_result = store.append(&t, vec![bad_checkpoint]);
        assert!(
            matches!(bad_checkpoint_result, Err(StoreError::InvalidEvent(ref field)) if field == "checkpoint lines are written by the store"),
            "{bad_checkpoint_result:?}"
        );
        store
            .append(
                &t,
                vec![
                    input("i", "q"),
                    started("r", &["i"]),
                    finished("r", RunOutcome::Completed),
                ],
            )
            .unwrap();
        let log = log_text(dir.path(), "mode");
        let checkpoint: serde_json::Value = serde_json::from_str(
            log.lines()
                .rev()
                .find(|line| line.contains("\"type\":\"checkpoint\""))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(checkpoint["card"]["engine"]["interactionMode"], "plan");
        assert!(checkpoint["card"].get("interactionMode").is_none());
    }
    let (store, _) = open(dir.path());
    assert_eq!(
        store.card(&t).unwrap().unwrap().engine.interaction_mode,
        Some(ProviderInteractionMode::Plan)
    );
    let cache: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/mode/card.json")).unwrap())
            .unwrap();
    assert!(cache["card"].get("interactionMode").is_none());
}

#[test]
fn append_refuses_future_item_body() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&thread, vec![input("i", "q"), started("r", &["i"])])
        .unwrap();
    let event = item(
        "r",
        "future",
        serde_json::json!({"type":"future_item", "data": {"a":1}}),
    );
    let err = store.append(&thread, vec![event]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref s) if s.contains("item.type")),
        "{err:?}"
    );
}

#[test]
fn future_item_replays_and_survives_checkpoint_and_card_cache() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
    }
    let body = serde_json::json!({"type":"future_item", "z":[1,null,{"nested":true, "numbers":[9007199254740991_i64, -9007199254740991_i64, 0.1, 1e-7, 123.456]}], "a":"value"});
    let LogEvent::ItemCompleted(completed) = item("r", "future", body.clone()) else {
        panic!()
    };
    let expected = serde_json::to_value(&completed.item).unwrap();
    assert_eq!(expected["z"], body["z"]);
    let mut request = match request("q", None, RequestKind::Unknown("future_request".into())) {
        LogEvent::RequestOpened(value) => value,
        _ => panic!(),
    };
    request.item = Some(Box::new(completed.item.clone()));
    for (seq, event) in [
        (2, LogEvent::ItemCompleted(completed)),
        (3, LogEvent::RequestOpened(request)),
    ] {
        let line = LogLine::new(seq, "2026-11-29T00:00:00Z", event);
        append_raw(
            dir.path(),
            "t",
            format!("{}\n", serde_json::to_string(&line).unwrap()).as_bytes(),
        );
    }
    let (store, report) = open(dir.path());
    assert!(report.corrupt.is_empty(), "{:?}", report.corrupt);
    let (_, fold) = replay(dir.path(), "t");
    assert_eq!(
        serde_json::to_value(fold.open_requests[0].item.as_ref().unwrap()).unwrap(),
        expected
    );
    store
        .append(
            &t,
            vec![
                input("i", "x"),
                started("r", &["i"]),
                finished("r", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let checkpoint = log_text(dir.path(), "t")
        .lines()
        .rev()
        .find(|l| l.contains("\"type\":\"checkpoint\""))
        .unwrap()
        .to_owned();
    let checkpoint: serde_json::Value = serde_json::from_str(&checkpoint).unwrap();
    assert_eq!(checkpoint["fold"]["openRequests"][0]["item"], expected);
    let cache: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/t/card.json")).unwrap())
            .unwrap();
    assert_eq!(cache["fold"]["openRequests"][0]["item"], expected);
}

#[test]
fn append_rejects_future_values_with_field_name() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    let mut invalid = created("bad", "/w");
    invalid.engine.runtime_mode = RuntimeMode::Unknown("future".into());
    assert!(matches!(
        store.create_thread(Some(tid("bad")), invalid),
        Err(StoreError::InvalidEvent(_))
    ));
    assert!(!dir.path().join("threads/bad").exists());
    store
        .create_thread(Some(t.clone()), created("s", "/w"))
        .unwrap();
    for (event, field) in [
        (
            request("q", None, RequestKind::Unknown("future".into())),
            "kind",
        ),
        (
            resolved("q", RequestOutcome::Unknown("future".into())),
            "outcome",
        ),
        (
            input_mode("i", "x", InputMode::Unknown("future".into())),
            "mode",
        ),
    ] {
        let err = store.append(&t, vec![event]).unwrap_err();
        assert!(
            matches!(err, StoreError::InvalidEvent(ref message) if message.contains(field)),
            "{err:?}"
        );
        // Refused before anything was written: the thread stays writable (the host refuses the
        // command and never fences the thread on it).
        assert!(err.is_refused_write(), "{err:?}");
    }
    store.append(&t, vec![input("ok", "valid")]).unwrap();
    assert_eq!(store.card(&t).unwrap().unwrap().applied_seq, 2);
    assert!(!StoreError::Io(std::io::Error::other("disk")).is_refused_write());
    assert!(
        !StoreError::Poisoned {
            thread: "t".into(),
            detail: "sync".into()
        }
        .is_refused_write()
    );
}

#[test]
fn future_enums_replay_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
    }
    let events = vec![
        input("i", "hello"),
        started("r", &["i"]),
        delivered(
            "i",
            "r",
            DeliveredAs::Turn,
            DeliveryOutcome::Unknown("future_delivery".into()),
        ),
        request("q", Some("r"), RequestKind::Unknown("future_kind".into())),
        resolved("q", RequestOutcome::Unknown("future_outcome".into())),
        finished("r", RunOutcome::Unknown("future_run".into())),
        request("open", None, RequestKind::Unknown("future_open".into())),
    ];
    for (i, event) in events.into_iter().enumerate() {
        let line = LogLine::new(i as u64 + 2, "2026-11-29T00:00:00Z", event);
        append_raw(
            dir.path(),
            "t",
            format!("{}\n", serde_json::to_string(&line).unwrap()).as_bytes(),
        );
    }
    for _ in 0..2 {
        let (store, report) = open(dir.path());
        assert!(report.corrupt.is_empty(), "{:?}", report.corrupt);
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let card = store.card(&t).unwrap().unwrap();
        assert_eq!(card.open_asks, 1);
        let (_, fold) = replay(dir.path(), "t");
        assert!(fold.queued_inputs.is_empty());
        assert_eq!(fold.held_inputs[0].inputs[0].input_id.as_str(), "i");
        assert_eq!(
            fold.last_run_outcome,
            Some(RunOutcome::Unknown("future_run".into()))
        );
        assert!(
            fold.open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Unknown("future_open".into()))
        );
        assert!(
            !fold
                .open_requests
                .iter()
                .any(|r| r.request_id.as_str() == "q")
        );
    }
}

#[test]
fn cached_card_with_future_enum_loads_without_refolding() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
    }
    let path = dir.path().join("threads/t/card.json");
    let mut card: CardFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    card.card.kind = ThreadKind::Unknown("future_thread".into());
    card.card.needs_you = Some(NeedsYou {
        kind: RequestKind::Unknown("future_request".into()),
        summary: "future".into(),
        request_id: None,
    });
    card.fold.last_run_outcome = Some(RunOutcome::Unknown("future_run".into()));
    std::fs::write(&path, serde_json::to_vec(&card).unwrap()).unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, report) = open(dir.path());
    assert!(report.unsupported.is_empty());
    assert!(report.corrupt.is_empty());
    assert!(report.refolded.is_empty());
    assert_eq!(
        store.card(&t).unwrap().unwrap().kind,
        ThreadKind::Unknown("future_thread".into())
    );
    assert_eq!(
        store.card(&t).unwrap().unwrap().needs_you.unwrap().kind,
        RequestKind::Unknown("future_request".into())
    );
    assert_eq!(
        store.fold(&t).unwrap().unwrap().last_run_outcome,
        Some(RunOutcome::Unknown("future_run".into()))
    );
    let saved: CardFile = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved.card.kind, ThreadKind::Unknown("future_thread".into()));
}

#[test]
fn future_delivery_holds_pending_steer() {
    let mut card = goat2_thread_store::fold::initial(
        &tid("t"),
        &created("s", "/w"),
        &Epoch::new("e"),
        1,
        "now",
    )
    .0;
    let mut fold = Fold::default();
    let events = vec![
        input("i", "x"),
        started("r", &[]),
        LogEvent::InputSteering(InputSteering {
            input_id: InputId::new("i"),
            run_id: RunId::new("r"),
        }),
        delivered(
            "i",
            "r",
            DeliveredAs::Steer,
            DeliveryOutcome::Unknown("future".into()),
        ),
    ];
    for (i, event) in events.into_iter().enumerate() {
        goat2_thread_store::fold::apply(
            &mut card,
            &mut fold,
            &LogLine::new(i as u64 + 2, "now", event),
        );
    }
    assert!(fold.pending_steers.is_empty());
    assert!(fold.queued_inputs.is_empty());
    assert!(fold.steered_inputs.is_empty());
    assert_eq!(fold.held_inputs[0].inputs[0].input_id.as_str(), "i");
}

#[test]
fn future_request_outcome_closes_without_requeue() {
    let (mut card, mut fold) = goat2_thread_store::fold::initial(
        &tid("t"),
        &created("s", "/w"),
        &Epoch::new("e"),
        1,
        "now",
    );
    let events = vec![
        input("i", "x"),
        started("r", &["i"]),
        finished("r", RunOutcome::Unknown("future_run".into())),
        resolved(
            "resend:r",
            RequestOutcome::Unknown("future_resolution".into()),
        ),
    ];
    for (i, event) in events.into_iter().enumerate() {
        goat2_thread_store::fold::apply(
            &mut card,
            &mut fold,
            &LogLine::new(i as u64 + 2, "now", event),
        );
    }
    assert!(fold.open_requests.is_empty());
    assert!(fold.held_inputs.is_empty());
    assert!(fold.queued_inputs.is_empty());
}

#[test]
fn future_delivery_kind_behaves_as_turn() {
    let (mut card, mut fold) = goat2_thread_store::fold::initial(
        &tid("t"),
        &created("s", "/w"),
        &Epoch::new("e"),
        1,
        "now",
    );
    let events = vec![
        input("i", "x"),
        started("r", &["i"]),
        delivered(
            "i",
            "r",
            DeliveredAs::Unknown("future_as".into()),
            DeliveryOutcome::Accepted,
        ),
    ];
    for (i, event) in events.into_iter().enumerate() {
        goat2_thread_store::fold::apply(
            &mut card,
            &mut fold,
            &LogLine::new(i as u64 + 2, "now", event),
        );
    }
    assert!(fold.active_run_reached_engine);
    assert!(fold.queued_inputs.is_empty());
    assert!(fold.steered_inputs.is_empty());
    assert!(fold.pending_steers.is_empty());
}

#[test]
fn unknown_values_survive_index_and_checkpoint_writes() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
    }
    let line = LogLine::new(
        2,
        "2026-11-29T00:00:00Z",
        request(
            "q",
            None,
            RequestKind::Unknown("future_checkpoint_kind".into()),
        ),
    );
    append_raw(
        dir.path(),
        "t",
        format!("{}\n", serde_json::to_string(&line).unwrap()).as_bytes(),
    );
    {
        let (store, report) = open(dir.path());
        assert!(report.corrupt.is_empty());
        store
            .append(
                &t,
                vec![
                    input("i", "x"),
                    started("r", &["i"]),
                    finished("r", RunOutcome::Completed),
                ],
            )
            .unwrap();
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        let doc: String = db
            .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(doc.contains("\"future_checkpoint_kind\""), "{doc}");
        let text = log_text(dir.path(), "t");
        let checkpoint = text
            .lines()
            .rev()
            .find(|line| line.contains("\"type\":\"checkpoint\""))
            .unwrap();
        assert!(
            checkpoint.contains("\"future_checkpoint_kind\""),
            "{checkpoint}"
        );
    }
    let (store, report) = open(dir.path());
    assert!(report.corrupt.is_empty());
    assert!(
        store
            .fold(&t)
            .unwrap()
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Unknown("future_checkpoint_kind".into()))
    );
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    let doc: String = db
        .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(doc.contains("\"future_checkpoint_kind\""));
    assert!(
        log_text(dir.path(), "t")
            .lines()
            .filter(|l| l.contains("\"type\":\"checkpoint\""))
            .any(|l| l.contains("\"future_checkpoint_kind\""))
    );
}

#[test]
fn restart_cancels_unknown_request_on_active_run_without_resending() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("s", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![input("i", "x"), started("r", &["i"]), accepted("r")],
            )
            .unwrap();
        goat2_thread_store::testing::crash(store);
    }
    let line = LogLine::new(
        5,
        "2026-11-29T00:00:00Z",
        request(
            "q",
            Some("r"),
            RequestKind::Unknown("future_active_kind".into()),
        ),
    );
    append_raw(
        dir.path(),
        "t",
        format!("{}\n", serde_json::to_string(&line).unwrap()).as_bytes(),
    );
    for expected_settled in [1, 0] {
        let (store, report) = open(dir.path());
        assert_eq!(report.settled.len(), expected_settled);
        let fold = store.fold(&t).unwrap().unwrap();
        assert!(fold.open_requests.is_empty(), "{:?}", fold.open_requests);
        assert!(fold.queued_inputs.is_empty());
        assert!(fold.held_inputs.is_empty());
    }
}

/// An unknown `as` is a turn, and a turn never settles a pending steer: whatever the outcome
/// (known or newer), the steer stays in its send window until its own steer outcome or the run's
/// end moves it (review P2 on 70ecdd0).
#[test]
fn future_delivery_kind_never_moves_a_pending_steer() {
    let outcomes = [
        DeliveryOutcome::Accepted,
        DeliveryOutcome::Declined,
        DeliveryOutcome::Refused,
        DeliveryOutcome::KnownUnknown,
        DeliveryOutcome::Unknown("future_outcome".into()),
    ];
    for outcome in outcomes {
        let (mut card, mut fold) = goat2_thread_store::fold::initial(
            &tid("t"),
            &created("s", "/w"),
            &Epoch::new("e"),
            1,
            "now",
        );
        let events = vec![
            input("i", "x"),
            started("r", &["i"]),
            input_mode("s", "steer this", InputMode::Steer),
            LogEvent::InputSteering(InputSteering {
                input_id: InputId::new("s"),
                run_id: RunId::new("r"),
            }),
            delivered(
                "s",
                "r",
                DeliveredAs::Unknown("future_as".into()),
                outcome.clone(),
            ),
        ];
        for (i, event) in events.into_iter().enumerate() {
            goat2_thread_store::fold::apply(
                &mut card,
                &mut fold,
                &LogLine::new(i as u64 + 2, "now", event),
            );
        }
        let pending: Vec<_> = fold
            .pending_steers
            .iter()
            .map(|q| q.input_id.as_str())
            .collect();
        assert_eq!(pending, vec!["s"], "{outcome:?}");
        assert!(fold.held_inputs.is_empty(), "{outcome:?}");
        assert!(fold.steered_inputs.is_empty(), "{outcome:?}");
    }
}
