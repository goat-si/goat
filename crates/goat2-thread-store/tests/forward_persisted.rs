mod common;
use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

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
    }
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
