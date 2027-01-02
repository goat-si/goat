use super::*;

fn sample_created() -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "Context fold test".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            provider_instance_id: ProviderInstanceId::new("pi-1"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("pi-1"),
                model: "gpt-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            interaction_mode: None,
            cwd: "/w".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        google_workspace_connectors: None,
    }
}

#[test]
fn input_accepted_context_records_fold_into_queued_input_and_round_trip() {
    let tid = ThreadId::new("t-ctx");
    let epoch = Epoch::new("ep-1");
    let created = sample_created();
    let (mut card, mut fold) = initial(&tid, &created, &epoch, 1, "2026-12-02T00:00:00Z");

    let records = vec![
        ComposerContextRecord::Tab {
            mention_id: "tab_1".into(),
            tab_id: "t-9".into(),
            title: Some("Specs".into()),
            url: Some("https://example.com/specs".into()),
            environment_id: Some("env-local".into()),
            browser_instance_id: None,
        },
        ComposerContextRecord::Window {
            mention_id: "win_1".into(),
            app_bundle_id: "com.apple.Terminal".into(),
            window_id: "w-3".into(),
            app_name: Some("Terminal".into()),
            window_title: Some("goat2".into()),
        },
    ];

    let line = LogLine::new(
        2,
        "2026-12-02T00:00:01Z",
        LogEvent::InputAccepted(InputAccepted {
            input_id: InputId::new("in-1"),
            from: InputSource::User,
            mode: InputMode::Followup,
            text: "Check @tab_1 and @win_1".into(),
            attachments: Vec::new(),
            context_records: records.clone(),
            client_request_id: "cr-1".into(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }),
    );
    apply(&mut card, &mut fold, &line);

    assert_eq!(fold.queued_inputs.len(), 1);
    assert_eq!(fold.queued_inputs[0].context_records, records);

    // Round-trip the Fold through JSON and ensure contextRecords survive intact.
    let fold_json = serde_json::to_value(&fold).unwrap();
    assert_eq!(
        fold_json["queuedInputs"][0]["contextRecords"],
        serde_json::to_value(&records).unwrap()
    );
    let decoded_fold: Fold = serde_json::from_value(fold_json).unwrap();
    assert_eq!(decoded_fold, fold);

    // An input without context_records omits `contextRecords` on the wire.
    let plain_line = LogLine::new(
        3,
        "2026-12-02T00:00:02Z",
        LogEvent::InputAccepted(InputAccepted {
            input_id: InputId::new("in-2"),
            from: InputSource::User,
            mode: InputMode::Followup,
            text: "Plain message".into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: "cr-2".into(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }),
    );
    apply(&mut card, &mut fold, &plain_line);
    let fold_json = serde_json::to_value(&fold).unwrap();
    assert!(fold_json["queuedInputs"][1].get("contextRecords").is_none());

    // Reordering or changing mode without replacing text preserves context_records.
    let mode_only = LogLine::new(
        4,
        "2026-12-02T00:00:03Z",
        LogEvent::InputChanged(InputChanged {
            input_id: InputId::new("in-1"),
            text: None,
            mode: Some(InputMode::Steer),
            cancelled: None,
            position: None,
            starts_run: None,
        }),
    );
    apply(&mut card, &mut fold, &mode_only);
    assert_eq!(fold.queued_inputs[0].context_records, records);

    // Editing the queued text clears stale context_records so deleted mentions never bind.
    let edited = LogLine::new(
        5,
        "2026-12-02T00:00:04Z",
        LogEvent::InputChanged(InputChanged {
            input_id: InputId::new("in-1"),
            text: Some("Edited without mentions".into()),
            mode: None,
            cancelled: None,
            position: None,
            starts_run: None,
        }),
    );
    apply(&mut card, &mut fold, &edited);
    assert!(fold.queued_inputs[0].context_records.is_empty());
}

#[test]
fn preparing_worktree_card_omits_effective_cwd_until_ready_while_local_keeps_root() {
    let epoch = Epoch::new("ep-wt");
    // 1. Local (root) thread advertises workspace.root as effective_cwd.
    let mut local_created = sample_created();
    local_created.engine.cwd = "/repo/main".into();
    local_created.workspace = Some(ThreadWorkspace {
        mode: ThreadEnvMode::Local,
        root: "/repo/main".into(),
        worktree_path: None,
        branch: Some("main".into()),
        base_ref: None,
        managed: false,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    });
    let (local_card, _) = initial(
        &ThreadId::new("t-local"),
        &local_created,
        &epoch,
        1,
        "2026-12-03T05:00:00Z",
    );
    assert_eq!(local_card.effective_cwd.as_deref(), Some("/repo/main"));

    // 2. Preparing worktree thread (no worktree_path yet) omits effective_cwd (never /repo/main).
    let mut wt_created = sample_created();
    wt_created.engine.cwd = "/repo/main".into();
    wt_created.workspace = Some(ThreadWorkspace {
        mode: ThreadEnvMode::Worktree,
        root: "/repo/main".into(),
        worktree_path: None,
        branch: None,
        base_ref: Some("HEAD".into()),
        managed: true,
        preparation: Some(WorktreePreparation::Preparing),
        note: None,
        repository: None,
        same_repository: None,
    });
    let (mut wt_card, mut wt_fold) = initial(
        &ThreadId::new("t-wt"),
        &wt_created,
        &epoch,
        1,
        "2026-12-03T05:00:00Z",
    );
    assert_eq!(wt_card.effective_cwd, None);

    // 3. Preparation fails: still omits effective_cwd (never falls back to /repo/main).
    let failed = LogLine::new(
        2,
        "2026-12-03T05:00:01Z",
        LogEvent::ThreadChanged(Box::new(ThreadChanged {
            workspace: Some(Some(ThreadWorkspace {
                preparation: Some(WorktreePreparation::Failed),
                ..wt_created.workspace.clone().unwrap()
            })),
            ..Default::default()
        })),
    );
    apply(&mut wt_card, &mut wt_fold, &failed);
    assert_eq!(wt_card.effective_cwd, None);

    // 4. Preparation completes (Ready + worktree_path): effective_cwd becomes the worktree path.
    let ready = LogLine::new(
        3,
        "2026-12-03T05:00:02Z",
        LogEvent::ThreadChanged(Box::new(ThreadChanged {
            workspace: Some(Some(ThreadWorkspace {
                worktree_path: Some("/worktrees/t-wt".into()),
                branch: Some("goat/12345678".into()),
                preparation: Some(WorktreePreparation::Ready),
                ..wt_created.workspace.unwrap()
            })),
            ..Default::default()
        })),
    );
    apply(&mut wt_card, &mut wt_fold, &ready);
    assert_eq!(wt_card.effective_cwd.as_deref(), Some("/worktrees/t-wt"));
}

#[test]
fn a_quote_stays_with_its_queued_input_also_when_the_text_is_edited() {
    let created = sample_created();
    let (id, epoch) = (ThreadId::new("t-quote"), Epoch::new("ep-1"));
    let (mut card, mut fold) = initial(&id, &created, &epoch, 1, "2026-12-02T00:00:00Z");
    let quote =
        serde_json::json!({ "excerpt": "The table", "messageId": "msg_1", "authorLabel": "GOAT" });
    for (seq, event) in [
        (
            2,
            serde_json::json!({
                "type": "input.accepted", "inputId": "in-1", "from": { "kind": "user" }, "mode": "followup",
                "text": "why?", "clientRequestId": "cr-1", "quotedMessage": quote,
            }),
        ),
        (
            3,
            serde_json::json!({ "type": "input.changed", "inputId": "in-1", "text": "why row two?" }),
        ),
    ] {
        let event: LogEvent = serde_json::from_value(event).unwrap();
        apply(
            &mut card,
            &mut fold,
            &LogLine::new(seq, "2026-12-02T00:00:01Z", event),
        );
        let kept = serde_json::to_value(&fold).unwrap();
        assert_eq!(
            kept["queuedInputs"][0]["quotedMessage"], quote,
            "after line {seq}"
        );
        assert_eq!(serde_json::from_value::<Fold>(kept).unwrap(), fold);
    }
    assert_eq!(fold.queued_inputs[0].text, "why row two?");
}

#[test]
fn control_slash_command_preserves_pending_carryover_until_ordinary_turn() {
    let created = sample_created();
    let (id, epoch) = (ThreadId::new("t-carry"), Epoch::new("ep-1"));
    let (mut card, mut fold) = initial(&id, &created, &epoch, 1, "2026-12-02T00:00:00Z");
    let feed = |card: &mut ThreadCard, fold: &mut Fold, seq: u64, value: serde_json::Value| {
        let event: LogEvent = serde_json::from_value(value).unwrap();
        apply(
            card,
            fold,
            &LogLine::new(seq, "2026-12-02T00:00:01Z", event),
        );
    };
    feed(
        &mut card,
        &mut fold,
        2,
        serde_json::json!({
            "type": "branch.switched",
            "activeHeadRunId": "r1",
            "previousHeadRunId": "r1",
            "rewoundBeforeRunId": "r2",
            "executionMode": "context_carryover",
        }),
    );
    assert!(
        fold.branch_state
            .as_ref()
            .and_then(|b| b.pending_carryover.as_ref())
            .is_some()
    );
    // Control slash command `/status` does not clear pending carryover.
    for (seq, ev) in [
        (
            3,
            serde_json::json!({"type": "input.accepted", "inputId": "in-s", "from": {"kind": "user"}, "mode": "steer", "text": "/status", "clientRequestId": "c1"}),
        ),
        (
            4,
            serde_json::json!({"type": "run.started", "runId": "r2", "generation": 1, "inputIds": ["in-s"]}),
        ),
        (
            5,
            serde_json::json!({"type": "input.delivered", "inputId": "in-s", "runId": "r2", "as": "turn", "outcome": "accepted"}),
        ),
        (
            6,
            serde_json::json!({"type": "run.finished", "runId": "r2", "outcome": "completed"}),
        ),
    ] {
        feed(&mut card, &mut fold, seq, ev);
    }
    assert!(
        fold.branch_state
            .as_ref()
            .and_then(|b| b.pending_carryover.as_ref())
            .is_some(),
        "/status must preserve pending carryover"
    );
    // Next ordinary prompt consumes and clears pending carryover.
    for (seq, ev) in [
        (
            7,
            serde_json::json!({"type": "input.accepted", "inputId": "in-o", "from": {"kind": "user"}, "mode": "steer", "text": "continue work", "clientRequestId": "c2"}),
        ),
        (
            8,
            serde_json::json!({"type": "run.started", "runId": "r3", "generation": 1, "inputIds": ["in-o"]}),
        ),
        (
            9,
            serde_json::json!({"type": "input.delivered", "inputId": "in-o", "runId": "r3", "as": "turn", "outcome": "accepted"}),
        ),
    ] {
        feed(&mut card, &mut fold, seq, ev);
    }
    assert_eq!(fold.branch_state.unwrap().pending_carryover, None);
}
