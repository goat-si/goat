use super::*;
use crate::core::fork::source::resolve_source_point;
use goat2_contracts::{
    BranchSwitched, Checkpoint, DeliveredAs, DeliveryOutcome, EngineConfig, Fold, FollowUpMode,
    InputAccepted, InputDelivered, InputMode, InputSource, ItemCompleted, ItemId, ModelSelection,
    RunAccepted, RunFinished, RunStarted, RuntimeMode, SessionClearReason, SessionCleared,
    ThreadCard, ThreadCreated, ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
};

fn ts() -> String {
    "2026-12-16T00:00:00Z".to_owned()
}

fn created_line(seq: u64) -> LogLine {
    LogLine::new(
        seq,
        ts(),
        LogEvent::ThreadCreated(Box::new(ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "Test".into(),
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
                provider_instance_id: ProviderInstanceId::new("codex"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                cwd: "/tmp".into(),
                runtime_mode: RuntimeMode::FullAccess,
                interaction_mode: None,
            },
            follow_up_mode: FollowUpMode::Steer,
            google_workspace_connectors: None,
        })),
    )
}

fn append_turn(
    lines: &mut Vec<LogLine>,
    run: &str,
    input: &str,
    user_text: &str,
    reply_text: &str,
    session_id: &str,
) {
    let mut seq = lines.last().map_or(0, |l| l.seq);
    let run_id = RunId::new(run);
    let input_id = InputId::new(input);
    seq += 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::InputAccepted(InputAccepted {
            input_id: input_id.clone(),
            client_request_id: format!("req_{input}"),
            from: InputSource::User,
            text: user_text.into(),
            mode: InputMode::Steer,
            attachments: Vec::new(),
            context_records: Vec::new(),
            starts_run: true,
            kind: None,
            source: None,
            request_hash: None,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }),
    ));
    seq += 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::RunStarted(RunStarted {
            run_id: run_id.clone(),
            input_ids: vec![input_id.clone()],
            generation: 1,
            engine_ref: Some(EngineRef {
                driver: EngineDriver::Codex,
                id: session_id.into(),
            }),
        }),
    ));
    seq += 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::RunAccepted(RunAccepted {
            run_id: run_id.clone(),
            engine_turn_ref: Some(EngineTurnRef {
                driver: EngineDriver::Codex,
                id: format!("turn_{run}"),
            }),
            actual_execution: None,
        }),
    ));
    seq += 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::InputDelivered(InputDelivered {
            input_id,
            run_id: run_id.clone(),
            delivered_as: DeliveredAs::Turn,
            outcome: DeliveryOutcome::Accepted,
        }),
    ));
    seq += 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: run_id.clone(),
            item: TurnItem {
                id: ItemId::new(format!("msg_{run}")),
                thread_id: ThreadId::new("thr_1"),
                run_id: Some(run_id.clone()),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 1,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(ts()),
                completed_at: Some(ts()),
                updated_at: ts(),
                body: TurnItemBody::AssistantMessage {
                    message_id: format!("msg_{run}").into(),
                    text: reply_text.into(),
                    streaming: false,
                    phase: None,
                    delivery: None,
                    attachments: None,
                },
            },
            engine_locator: None,
            blob: None,
            full_item: None,
        })),
    ));
    seq += 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::RunFinished(RunFinished {
            run_id,
            outcome: RunOutcome::Completed,
            reason: None,
            stopped_by: None,
            token_usage: None,
            model_unavailable: None,
        }),
    ));
}

#[test]
fn tree_resolves_nested_mru_leaves_and_isolates_active_context() {
    let mut lines = vec![created_line(1)];
    append_turn(&mut lines, "run_1", "in_1", "Build X", "Built X", "sess_a");
    append_turn(
        &mut lines,
        "run_2",
        "in_2",
        "Use SQLite",
        "SQLite done",
        "sess_a",
    );
    append_turn(
        &mut lines,
        "run_3",
        "in_3",
        "Add index",
        "Index done",
        "sess_a",
    );

    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: Some(RunId::new("run_1")),
            previous_head_run_id: Some(RunId::new("run_3")),
            rewound_before_run_id: Some(RunId::new("run_2")),
            execution_mode: BranchExecutionMode::ContextCarryover,
            engine_ref: None,
            restored_checkpoint_turn: None,
        })),
    ));
    append_turn(
        &mut lines,
        "run_4",
        "in_4",
        "Use Postgres",
        "Postgres done",
        "sess_b",
    );

    let tree = BranchTree::from_lines(&lines, None);
    assert_eq!(tree.active_head, Some(RunId::new("run_4")));
    assert_eq!(
        tree.parent_of(&RunId::new("run_2")),
        Some(Some(RunId::new("run_1")))
    );
    assert_eq!(
        tree.parent_of(&RunId::new("run_4")),
        Some(Some(RunId::new("run_1")))
    );
    assert_eq!(
        tree.resolve_leaf(&RunId::new("run_2")),
        Some(RunId::new("run_3"))
    );
    assert_eq!(
        tree.resolve_leaf(&RunId::new("run_4")),
        Some(RunId::new("run_4"))
    );

    let provider = ProviderInstanceId::new("codex");
    assert_eq!(
        tree.proven_native_resume_ref(&RunId::new("run_3"), &provider)
            .map(|r| r.id),
        Some("sess_a".into())
    );
    assert_eq!(
        tree.proven_native_resume_ref(&RunId::new("run_1"), &provider),
        None
    );

    let active = active_branch_lines_at(&lines, None, None);
    let texts: Vec<&str> = active
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputAccepted(i) => Some(i.text.as_str()),
            LogEvent::ItemCompleted(c) => match &c.item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec!["Build X", "Built X", "Use Postgres", "Postgres done"]
    );

    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: Some(RunId::new("run_3")),
            previous_head_run_id: Some(RunId::new("run_4")),
            rewound_before_run_id: None,
            execution_mode: BranchExecutionMode::NativeResume,
            engine_ref: Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "sess_a".into(),
            }),
            restored_checkpoint_turn: None,
        })),
    ));
    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::SessionCleared(SessionCleared {
            reason: SessionClearReason::UserClear,
            cleared_by: None,
        }),
    ));
    let tree_after_clear = BranchTree::from_lines(&lines, None);
    assert_eq!(
        tree_after_clear.proven_native_resume_ref(&RunId::new("run_3"), &provider),
        None
    );
    let b2_lines = active_branch_lines_at(&lines, Some(&RunId::new("run_4")), None);
    assert!(
        b2_lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == "Use Postgres"))
    );
    assert!(
        b2_lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == "Build X"))
    );
}

#[test]
fn out_of_order_lines_normalize_chronologically_and_keep_accepted_steers() {
    let mut lines = vec![created_line(1)];
    append_turn(&mut lines, "run_1", "in_1", "Main prompt", "Done", "sess_a");
    let steer_seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        steer_seq,
        ts(),
        LogEvent::InputAccepted(InputAccepted {
            input_id: InputId::new("in_steer"),
            client_request_id: "req_steer".into(),
            from: InputSource::User,
            text: "Steer clarification".into(),
            mode: InputMode::Steer,
            attachments: Vec::new(),
            context_records: Vec::new(),
            starts_run: false,
            kind: None,
            source: None,
            request_hash: None,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }),
    ));
    lines.push(LogLine::new(
        steer_seq + 1,
        ts(),
        LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new("in_steer"),
            run_id: RunId::new("run_1"),
            delivered_as: DeliveredAs::Steer,
            outcome: DeliveryOutcome::Accepted,
        }),
    ));

    // Supply lines in reverse order to verify P1-8 chronological normalization.
    let mut reversed = lines.clone();
    reversed.reverse();
    let bounded =
        active_branch_lines_at(&reversed, Some(&RunId::new("run_1")), Some(steer_seq + 1));
    assert!(
        bounded.windows(2).all(|w| w[0].seq <= w[1].seq),
        "active_branch_lines_at must normalize out-of-order inputs"
    );
    assert!(
        bounded.iter().any(
            |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == "Steer clarification")
        ),
        "accepted steers must remain in active-branch context"
    );
}

#[test]
fn default_fork_source_selects_active_branch_not_newer_inactive_sibling() {
    let mut lines = vec![created_line(1)];
    let dummy_card = |seq: u64| -> ThreadCard {
        serde_json::from_value(serde_json::json!({
            "appliedSeq": seq, "botId": null, "cardSeq": seq, "children": { "running": 0, "total": 0 },
            "engine": { "providerInstanceId": "codex", "modelSelection": { "instanceId": "codex", "model": "gpt-6.1-terra" },
                        "runtimeMode": "full-access", "cwd": "/tmp" },
            "engineRef": null, "epoch": "ep1", "followUpMode": "steer", "id": "thr_1", "kind": "user",
            "needsYou": null, "parent": null, "projectId": null, "status": "idle", "title": "Test",
            "updatedAt": ts(), "latestAnswerExcerpt": "", "archivedAt": null
        }))
        .unwrap()
    };

    append_turn(&mut lines, "run_a", "in_a", "Branch A", "Reply A", "sess_a");
    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::Checkpoint(Box::new(Checkpoint {
            card: dummy_card(seq),
            fold: Fold::default(),
        })),
    ));
    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: None,
            previous_head_run_id: Some(RunId::new("run_a")),
            rewound_before_run_id: Some(RunId::new("run_a")),
            execution_mode: BranchExecutionMode::FreshRoot,
            engine_ref: None,
            restored_checkpoint_turn: None,
        })),
    ));
    append_turn(&mut lines, "run_b", "in_b", "Branch B", "Reply B", "sess_b");
    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::Checkpoint(Box::new(Checkpoint {
            card: dummy_card(seq),
            fold: Fold::default(),
        })),
    ));
    // Switch back to Branch A.
    let seq = lines.last().unwrap().seq + 1;
    lines.push(LogLine::new(
        seq,
        ts(),
        LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: Some(RunId::new("run_a")),
            previous_head_run_id: Some(RunId::new("run_b")),
            rewound_before_run_id: None,
            execution_mode: BranchExecutionMode::ContextCarryover,
            engine_ref: None,
            restored_checkpoint_turn: None,
        })),
    ));
    let card = dummy_card(seq);
    let point = resolve_source_point(&card, &lines, None).expect("default fork source");
    assert_eq!(point.forked_from.run_id, Some(RunId::new("run_a")));
}

#[test]
fn native_fork_fallback_only_allows_unsupported_and_input_size_rejects_oversized() {
    assert_eq!(
        classify_rewind_fork_result(
            &EngineDriver::Codex,
            Ok(Err(goat2_engine_api::EngineError::Unsupported("no".into())))
        ),
        Ok((BranchExecutionMode::ContextCarryover, None))
    );
    assert!(classify_rewind_fork_result(&EngineDriver::Codex, Err(())).is_err());
    assert!(
        classify_rewind_fork_result(
            &EngineDriver::Codex,
            Ok(Err(goat2_engine_api::EngineError::Unavailable(
                "net".into()
            )))
        )
        .is_err()
    );

    let big_req = RewindBranchReq {
        client_request_id: "c1".into(),
        target_run_id: RunId::new("r1"),
        new_text: Some("x".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES + 1)),
        attachments: Vec::new(),
        context_records: Vec::new(),
        restore_checkpoint_turn: None,
        expected_plan_hash: None,
        edited_input_id: None,
        quoted_message: None,
        authority: None,
    };
    assert!(validate_rewind_request_input_size(&big_req).is_err());

    // The quote of the edited message counts too, before the session is retired.
    let mut near = RewindBranchReq {
        new_text: Some("x".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES - 1_000)),
        ..big_req
    };
    assert!(validate_rewind_request_input_size(&near).is_ok());
    near.quoted_message =
        serde_json::from_value(serde_json::json!({ "excerpt": "가".repeat(600) })).unwrap();
    assert!(validate_rewind_request_input_size(&near).is_err());
}

#[test]
fn a_rewind_with_files_names_a_well_formed_plan() {
    let hash = "a".repeat(64);
    assert!(check_rewind_restore_fields(None, None).is_ok());
    assert!(check_rewind_restore_fields(Some(0), Some(&hash)).is_ok());
    for bad in [None, Some(""), Some("abc"), Some("Z".repeat(64).as_str())] {
        assert!(
            check_rewind_restore_fields(Some(0), bad).is_err(),
            "{bad:?}"
        );
    }
}
