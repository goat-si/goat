use super::*;

#[test]
fn card_document_strips_new_child_counts() {
    let mut file: CardFile = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    file.card.children.needs_you = 2;
    file.card.children.failed = 3;
    file.card.children.done = 4;
    let doc = card_doc(&file.card, &file.fold).unwrap();
    let json: serde_json::Value = serde_json::from_str(&doc).unwrap();
    for key in ["needsYou", "failed", "done"] {
        assert!(json["card"]["children"].get(key).is_none());
    }
    let saved: CardFile = serde_json::from_str(&doc).unwrap();
    assert_eq!(
        (
            saved.card.children.needs_you,
            saved.card.children.failed,
            saved.card.children.done
        ),
        (0, 0, 0)
    );
}

#[test]
fn card_document_does_not_persist_wire_machine() {
    let mut file: CardFile = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    file.card.machine = Some(goat2_contracts::MachineRef {
        node_id: "remote".into(),
        name: "Remote".into(),
    });
    let doc = card_doc(&file.card, &file.fold).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("card.json");
    std::fs::write(&path, doc).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(value["card"].get("machine").is_none());
    assert_eq!(file.card.machine.unwrap().node_id, "remote");
}

#[test]
fn card_document_strips_wire_only_pull_requests_and_background_wake() {
    let mut file: CardFile = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    file.card.pull_requests = Some(vec![goat2_contracts::ThreadCardPullRequest {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: std::num::NonZeroU32::new(7).unwrap(),
        url: "https://github.com/owner/repo/pull/7".into(),
        state: goat2_contracts::PullRequestState::Open,
        title: "Wire PR".into(),
        head_branch: "feat/wire".into(),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some("2026-12-04T09:00:00Z".into()),
        merged_at: None,
        closed_at: None,
        linked_at: Some("2026-12-04T08:00:00Z".into()),
        review_decision: None,
        checks_state: None,
        mergeability: None,
        watching: true,
        watch_holding: true,
        watch_started_at: Some("2026-12-04T08:30:00Z".into()),
    }]);
    file.card.background_wake = true;
    file.card.can_promote_to_steer = Some(true);
    for doc in [
        card_doc(&file.card, &file.fold).unwrap(),
        index_doc(&file.card, &file.fold).unwrap(),
    ] {
        let value: serde_json::Value = serde_json::from_str(&doc).unwrap();
        assert!(
            value["card"].get("pullRequests").is_none(),
            "wire-only pullRequests must not be persisted: {doc}"
        );
        assert!(
            value["card"].get("backgroundWake").is_none(),
            "wire-only backgroundWake must not be persisted: {doc}"
        );
        assert!(
            value["card"].get("canPromoteToSteer").is_none(),
            "wire-only steer state must not be persisted: {doc}"
        );
    }
}

#[test]
fn restart_holds_accepted_and_pending_steers_once() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("restart-steers");
    let run = RunId::new("run");
    let cached: CardFile = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: cached.card.engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    let input = |id: &str| {
        LogEvent::InputAccepted(InputAccepted {
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            input_id: InputId::new(id),
            from: InputSource::User,
            mode: InputMode::Steer,
            text: id.into(),
            attachments: vec![],
            context_records: vec![],
            client_request_id: id.into(),
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        })
    };
    let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    store.create_thread(Some(id.clone()), created).unwrap();
    store
        .append(
            &id,
            vec![
                input("turn"),
                LogEvent::RunStarted(RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![InputId::new("turn")],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::InputDelivered(InputDelivered {
                    input_id: InputId::new("turn"),
                    run_id: run.clone(),
                    delivered_as: DeliveredAs::Turn,
                    outcome: DeliveryOutcome::Accepted,
                }),
                input("accepted"),
                input("pending"),
                LogEvent::InputSteering(InputSteering {
                    input_id: InputId::new("accepted"),
                    run_id: run.clone(),
                }),
                LogEvent::InputDelivered(InputDelivered {
                    input_id: InputId::new("accepted"),
                    run_id: run.clone(),
                    delivered_as: DeliveredAs::Steer,
                    outcome: DeliveryOutcome::Accepted,
                }),
                LogEvent::InputSteering(InputSteering {
                    input_id: InputId::new("pending"),
                    run_id: run.clone(),
                }),
            ],
        )
        .unwrap();
    testing::crash(store);
    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert_eq!(report.settled.len(), 1);
    let fold = store.fold(&id).unwrap().unwrap();
    assert!(fold.queued_inputs.is_empty());
    assert_eq!(fold.held_inputs.len(), 1);
    assert_eq!(
        fold.held_inputs[0]
            .inputs
            .iter()
            .map(|q| q.input_id.as_str())
            .collect::<Vec<_>>(),
        vec!["accepted", "pending"]
    );
    drop(store);
    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert!(report.settled.is_empty());
    assert_eq!(store.fold(&id).unwrap().unwrap(), fold);
}

#[test]
fn restart_with_twenty_read_steers_one_unread_and_one_pending_resends_only_unread_and_pending() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("restart-read-vs-unread-steers");
    let run = RunId::new("run");
    let cached: CardFile = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: cached.card.engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    let input = |id: &str| {
        LogEvent::InputAccepted(InputAccepted {
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            input_id: InputId::new(id),
            from: InputSource::User,
            mode: InputMode::Steer,
            text: id.into(),
            attachments: vec![],
            context_records: vec![],
            client_request_id: id.into(),
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        })
    };
    let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    store.create_thread(Some(id.clone()), created).unwrap();
    let mut events = vec![
        input("turn"),
        LogEvent::RunStarted(RunStarted {
            run_id: run.clone(),
            input_ids: vec![InputId::new("turn")],
            generation: 1,
            engine_ref: None,
        }),
        LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new("turn"),
            run_id: run.clone(),
            delivered_as: DeliveredAs::Turn,
            outcome: DeliveryOutcome::Accepted,
        }),
    ];
    for idx in 0..20 {
        let sid = format!("read-{idx}");
        events.push(input(&sid));
        events.push(LogEvent::InputSteering(InputSteering {
            input_id: InputId::new(&sid),
            run_id: run.clone(),
        }));
        events.push(LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new(&sid),
            run_id: run.clone(),
            delivered_as: DeliveredAs::Steer,
            outcome: DeliveryOutcome::Accepted,
        }));
        events.push(LogEvent::InputSteerRead(InputSteerRead {
            input_id: InputId::new(&sid),
            run_id: run.clone(),
        }));
    }
    // One accepted steer the engine has NOT read yet + one in-flight pending steer.
    events.push(input("unread-steer"));
    events.push(LogEvent::InputSteering(InputSteering {
        input_id: InputId::new("unread-steer"),
        run_id: run.clone(),
    }));
    events.push(LogEvent::InputDelivered(InputDelivered {
        input_id: InputId::new("unread-steer"),
        run_id: run.clone(),
        delivered_as: DeliveredAs::Steer,
        outcome: DeliveryOutcome::Accepted,
    }));
    events.push(input("pending-only"));
    events.push(LogEvent::InputSteering(InputSteering {
        input_id: InputId::new("pending-only"),
        run_id: run.clone(),
    }));
    store.append(&id, events).unwrap();
    testing::crash(store);

    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert_eq!(report.settled.len(), 1);
    let fold = store.fold(&id).unwrap().unwrap();
    assert!(fold.steered_inputs.is_empty());
    assert!(fold.pending_steers.is_empty());
    assert_eq!(fold.held_inputs.len(), 1);
    assert_eq!(
        fold.held_inputs[0]
            .inputs
            .iter()
            .map(|q| q.input_id.as_str())
            .collect::<Vec<_>>(),
        vec!["unread-steer", "pending-only"]
    );

    let out = store
        .append(
            &id,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: RequestId::new("resend:run"),
                outcome: RequestOutcome::Resend,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
    assert!(out.fold.held_inputs.is_empty());
    assert_eq!(
        out.fold
            .queued_inputs
            .iter()
            .map(|q| q.input_id.as_str())
            .collect::<Vec<_>>(),
        vec!["unread-steer", "pending-only"]
    );
}
