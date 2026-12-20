//! Extended edge-case, negative-validation, and contract-parity tests for `conversation_find`.

use goat2_contracts::ClientFrame;

use super::*;

#[test]
fn find_in_thread_rejects_conflated_pen_node_id_and_fences_stale_generations() {
    let mut engine = ConversationFindEngine::new();
    // 26-char lowercase base32 Pen transport node ID must be refused in MachineRef.nodeId (P0-01)
    let pen_id = "abcdefghijklmnopqrstuvwxyz";
    let err = engine.begin_find_in_thread(&FindInThreadRequestInput {
        req_id: "rf-bad".into(),
        thread_id: "thr-1".into(),
        query: "deploy".into(),
        machine: Some(WireMachineRefInput {
            node_id: pen_id.into(),
            name: "Bad Pen ID".into(),
        }),
        include_inherited: None,
    });
    assert!(
        matches!(err, Err(ConversationFindError::InvalidInput { field, .. }) if field == "machine.nodeId")
    );

    // Valid remote thread without explicit machine auto-populates closed MachineRef
    let t1 = engine
        .begin_find_in_thread(&FindInThreadRequestInput {
            req_id: "rf-1".into(),
            thread_id: "goat2-remote:node-remote-2:thr-77".into(),
            query: "deploy".into(),
            machine: None,
            include_inherited: Some(false),
        })
        .expect("ticket 1");
    assert!(t1.should_dispatch);
    let parsed: ClientFrame =
        serde_json::from_value(t1.frame.expect("frame")).expect("valid ClientFrame::FindInThread");
    match parsed {
        ClientFrame::FindInThread {
            thread_id,
            machine,
            include_inherited,
            ..
        } => {
            assert_eq!(thread_id.as_str(), "thr-77");
            let m = machine.expect("auto machine");
            assert_eq!(m.node_id, "node-remote-2");
            assert_eq!(m.name, "node-remote-2");
            assert_eq!(include_inherited, Some(false));
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    // Cancel advances generation and fences t1 response
    let cancel_gen = engine.cancel_find_in_thread();
    assert!(cancel_gen > t1.generation);
    let resp = r#"{"threadFindMatches":{"threadId":"thr-77","matches":[],"total":0,"scannedThroughSeq":12}}"#;
    let outcome = engine
        .apply_find_in_thread_response(t1.generation, resp)
        .expect("stale ok");
    assert!(matches!(
        outcome,
        FindInThreadApplyOutcome::StaleIgnored { .. }
    ));
}

#[test]
fn search_threads_full_optional_matrix_validates_against_contracts_and_rejects_bad_bounds() {
    let valid = build_history_search_frame(&HistorySearchRequestInput {
        req_id: "req-full".into(),
        client_request_id: "creq-full".into(),
        query: "migration".into(),
        scope: Some(HistorySearchScope::Project),
        thread_id: None,
        project_ids: Some(vec!["proj-a".into(), "proj-b".into()]),
        include_archived: Some(true),
        titles_only: Some(false),
        kinds: Some(vec!["user".into(), "bot".into()]),
        exclude_side_chats: Some(true),
        limit: Some(50),
        offset: Some(10),
        hosts: Some(vec!["host-1".into()]),
        since: Some("2026-01-01".into()),
        until: Some("2026-12-31T23:59:59Z".into()),
        roles: Some(vec!["user".into(), "assistant".into()]),
        hits_per_thread: None,
        context_messages: None,
    })
    .expect("valid full search_threads");

    let parsed: ClientFrame =
        serde_json::from_value(valid).expect("valid ClientFrame::SearchThreads");
    assert!(matches!(parsed, ClientFrame::SearchThreads { .. }));

    // Negative bounds
    let base = HistorySearchRequestInput {
        req_id: "r".into(),
        client_request_id: "c".into(),
        query: "ok".into(),
        scope: Some(HistorySearchScope::All),
        thread_id: None,
        project_ids: None,
        include_archived: None,
        titles_only: None,
        kinds: None,
        exclude_side_chats: None,
        limit: None,
        offset: None,
        hosts: None,
        since: None,
        until: None,
        roles: None,
        hits_per_thread: None,
        context_messages: None,
    };

    let mut short_q = base.clone();
    short_q.query = "a".into();
    assert!(build_history_search_frame(&short_q).is_err());

    let mut bad_limit = base.clone();
    bad_limit.limit = Some(51);
    assert!(build_history_search_frame(&bad_limit).is_err());

    let mut bad_offset = base.clone();
    bad_offset.offset = Some(-1);
    assert!(build_history_search_frame(&bad_offset).is_err());

    let mut bad_kind = base.clone();
    bad_kind.kinds = Some(vec!["alien".into()]);
    assert!(build_history_search_frame(&bad_kind).is_err());

    let mut bad_role = base.clone();
    bad_role.roles = Some(vec!["tool".into()]);
    assert!(build_history_search_frame(&bad_role).is_err());
}

#[test]
fn in_thread_find_step_wrap_close_guard_and_auto_reveal_once() {
    let mut engine = ConversationFindEngine::new();
    engine.open_find("env::thr-1".into(), Some("cat".into()), None);
    let snap = engine.update_find_entries(vec![
        ConversationFindEntry {
            id: "m1".into(),
            text: "cat one".into(),
        },
        ConversationFindEntry {
            id: "m2".into(),
            text: "cat two".into(),
        },
    ]);
    // Defaults to newest match (index 1)
    assert_eq!(snap.active_index, 1);
    assert_eq!(snap.counter_label, "2 of 2");
    assert_eq!(snap.compact_counter_label, "2/2");

    // Auto-reveal fires once per settled query
    let r1 = engine.consume_auto_reveal().expect("first auto-reveal");
    assert_eq!(r1.entry_id, "m2");
    assert!(engine.consume_auto_reveal().is_none());

    // Wrap forward from last -> 0, backward from 0 -> 1
    let next = engine.step_find(1);
    assert_eq!(next.active_index, 0);
    let prev = engine.step_find(-1);
    assert_eq!(prev.active_index, 1);

    // Closing a different conversation key does NOT close active bar
    let still_open = engine.close_find(Some("env::thr-other"));
    assert!(still_open.is_open);
    let closed = engine.close_find(Some("env::thr-1"));
    assert!(!closed.is_open);
    assert!(closed.matches.is_empty());
}

#[test]
fn new_task_option_descriptors_antigravity_unavailable_and_offline_send_gate() {
    let ctx = NewTaskProjectModelContext {
        providers: vec![NewTaskProviderInput {
            instance_id: "ag-1".into(),
            driver: "antigravity".into(),
            display_name: Some("Antigravity".into()),
            enabled: true,
            project_enabled_override: None,
            installed: true,
            auth_status: Some("authenticated".into()),
            availability: Some("unavailable".into()),
            continuation_group_key: None,
            hidden_models: vec![],
            model_order: vec![],
            update_required_models: vec![],
            models: vec![ModelCatalogEntryInput {
                slug: "gemini-4-neon".into(),
                name: "Gemini Neon".into(),
                sub_provider: None,
                is_default: true,
                is_legacy: false,
                is_custom: false,
                capabilities: Some(ModelCapabilitiesInput {
                    supports_reasoning_effort: true,
                    supported_efforts: vec!["low".into(), "high".into()],
                    default_effort: Some("high".into()),
                    option_descriptors: vec![NewTaskOptionDescriptor {
                        id: "thinking".into(),
                        allowed_values: vec![
                            NewTaskOptionValue::String("on".into()),
                            NewTaskOptionValue::String("off".into()),
                        ],
                        default_value: Some(NewTaskOptionValue::String("on".into())),
                    }],
                }),
            }],
        }],
        locked_provider_instance_id: None,
        include_hidden: false,
        draft_selection: Some(NormalizedModelSelection {
            instance_id: "ag-1".into(),
            model: "gemini-4-neon".into(),
            model_label: None,
            effort: Some("bogus".into()),
            options: vec![
                ProviderOptionSelection {
                    id: "thinking".into(),
                    value: NewTaskOptionValue::String("invalid".into()),
                },
                ProviderOptionSelection {
                    id: "unknownOpt".into(),
                    value: NewTaskOptionValue::Bool(true),
                },
            ],
        }),
        project_default_selection: None,
        sticky_selection: None,
        catalog_loaded: true,
    };

    let (sel, reason) = resolve_new_task_selection(&ctx);
    let sel = sel.expect("explicit draft kept");
    assert_eq!(sel.effort.as_deref(), Some("high"));
    // Invalid descriptor value falls back to default; unknown option dropped
    assert_eq!(sel.options.len(), 1);
    assert_eq!(sel.options[0].id, "thinking");
    assert_eq!(
        sel.options[0].value,
        NewTaskOptionValue::String("on".into())
    );
    assert_eq!(
        reason,
        Some(NewTaskUnavailableModelReason::AntigravityUnavailable)
    );

    // Offline draft still queues even if can_operate is false or model reason is set
    let offline_gate = resolve_new_task_send_gate(&NewTaskSendGateInput {
        draft_id: "d-off".into(),
        has_project: true,
        text: "Queue offline".into(),
        attachment_count: 0,
        failed_attachment_count: 0,
        pending_fleet_attachment_count: 0,
        is_fleet_draft: false,
        is_clone_blocking: false,
        is_submitting: false,
        is_voice_recording: false,
        is_checking_out: false,
        hydration_failed: false,
        is_environment_connected: false,
        can_operate: false,
        workspace_mode: NewTaskWorkspaceMode::Local,
        branch: None,
        is_git_repository: false,
        has_effective_selection: true,
        unavailable_reason: Some(NewTaskUnavailableModelReason::AntigravityUnavailable),
    });
    assert!(offline_gate.allowed);
    assert!(offline_gate.block_reason.is_none());
}

#[test]
fn awareness_duration_formatting_and_pr_watch_filtering() {
    assert_eq!(format_agent_duration(-5), "0ms");
    assert_eq!(format_agent_duration(0), "1ms");
    assert_eq!(format_agent_duration(999), "999ms");
    assert_eq!(format_agent_duration(9_960), "10s");
    assert_eq!(format_agent_duration(59_000), "59s");
    assert_eq!(format_agent_duration(3_665_000), "1h 1m 5s");

    // Busy parent thread suppresses PR watches; automatic/dismissed/closed watches are skipped
    let watches = vec![
        BackgroundWorkPrWatchInput {
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 1,
            automatic: true,
            dismissed: false,
            closed_or_merged: false,
            checks_pending: true,
            review_required: false,
        },
        BackgroundWorkPrWatchInput {
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 2,
            automatic: false,
            dismissed: false,
            closed_or_merged: false,
            checks_pending: false,
            review_required: true,
        },
    ];
    assert!(project_background_work_rollup(&[], &watches, true).is_none());
    let bg = project_background_work_rollup(&[], &watches, false).expect("PR #2 watch");
    assert_eq!(bg.total_count, 1);
    assert!(bg.waiting);
    assert_eq!(bg.rows[0].label, "PR #2 review");
    assert_eq!(bg.primary_icon, "eye");
}
